//! What a notification does when it, or a button on it, is clicked.
//!
//! The listener (`crate::notify`) tells what notifications say, not what they do. But the
//! toasts an app sent are kept in its history, as the XML the app made them of, and the
//! history can be read: there are the launch arguments, the buttons and the picture. (Windows
//! gives a program without a package the history of any other; a packaged app's it may
//! refuse.)
//!
//! Clicking then does what Windows does: an address (`activationType="protocol"`) is opened,
//! and an app that registered an activator (the property `System.AppUserModel
//! .ToastActivatorCLSID` of its shortcut, or `CustomActivator` in the registry) is called
//! through `INotificationActivationCallback`. For other apps, and Store apps (whose
//! activation is Windows' own), only the app itself can be opened.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.toastnotificationhistory.gethistory>
//! - <https://learn.microsoft.com/en-us/uwp/schemas/tiles/toastschema/schema-root>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/notificationactivationcallback/nn-notificationactivationcallback-inotificationactivationcallback>
//! - <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-appusermodel-toastactivatorclsid>
//!
//! Blocks (an app may have to start): worker threads in a multithreaded apartment only.

use std::path::PathBuf;

use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::UI::Notifications::ToastNotificationManager;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ToastActivatorCLSID;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoAllowSetForegroundWindow, CoCreateInstance,
};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Notifications::INotificationActivationCallback;
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

/// What a click does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Does {
    /// Opens this address.
    Address(String),
    /// Calls the app with these words.
    App(String),
    /// The notification goes.
    Goes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub text: String,
    pub does: Does,
}

/// A toast as its app made it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toast {
    /// Its first text, and the others in lines.
    pub title: String,
    pub body: String,
    /// What a click on it does, when the app says.
    pub click: Option<Does>,
    pub buttons: Vec<Button>,
    /// A picture of it, when that is a file.
    pub picture: Option<PathBuf>,
}

/// Windows shows no more.
const MAX_BUTTONS: usize = 5;

fn attribute(e: &XmlElement, name: &str) -> String {
    e.GetAttribute(&HSTRING::from(name))
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn elements(doc: &XmlDocument, name: &str) -> Vec<XmlElement> {
    doc.GetElementsByTagName(&HSTRING::from(name))
        .map(|l| l.into_iter().filter_map(|n| n.cast().ok()).collect())
        .unwrap_or_default()
}

/// An address that may be opened: a scheme of letters, and not a file of this PC.
fn address(s: &str) -> Option<String> {
    let (scheme, rest) = s.split_once(':')?;
    let plain = scheme.len() > 1
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let fine = plain && !rest.is_empty() && !scheme.eq_ignore_ascii_case("file");
    fine.then(|| s.to_string())
}

/// The file a picture's address is of; pictures of the internet are not fetched.
fn file_of(src: &str) -> Option<PathBuf> {
    let path = match src.get(..8) {
        Some(s) if s.eq_ignore_ascii_case("file:///") => src[8..].replace('/', "\\"),
        _ => src.to_string(),
    };
    let path = crate::startup::expand_env(&path.replace("%20", " "));
    let b = path.as_bytes();
    let local = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    local.then(|| PathBuf::from(path))
}

fn read(doc: &XmlDocument) -> crate::Result<Toast> {
    let root = doc.DocumentElement()?;
    let mut texts = Vec::new();
    for t in elements(doc, "text") {
        let t = t.InnerText()?.to_string_lossy().trim().to_string();
        if !t.is_empty() {
            texts.push(t);
        }
    }
    let mut texts = texts.into_iter();
    let launch = attribute(&root, "launch");
    let click = match attribute(&root, "activationType").as_str() {
        "protocol" => address(&launch).map(Does::Address),
        _ if launch.is_empty() => None,
        _ => Some(Does::App(launch)),
    };
    // What is written into the notification cannot be answered here.
    let answers = !elements(doc, "input").is_empty();
    let buttons = elements(doc, "action")
        .iter()
        .filter(|a| !answers && attribute(a, "placement") != "contextMenu")
        .filter_map(|a| {
            let (text, words) = (attribute(a, "content"), attribute(a, "arguments"));
            let does = match attribute(a, "activationType").as_str() {
                "protocol" => Does::Address(address(&words)?),
                "system" if words == "dismiss" => Does::Goes,
                "system" => return None,
                _ => Does::App(words),
            };
            (!text.trim().is_empty()).then_some(Button { text, does })
        })
        .take(MAX_BUTTONS)
        .collect();
    let picture = elements(doc, "image")
        .iter()
        .find_map(|i| file_of(&attribute(i, "src")));
    Ok(Toast {
        title: texts.next().unwrap_or_default(),
        body: texts.collect::<Vec<_>>().join("\n"),
        click,
        buttons,
        picture,
    })
}

/// The toasts of the app with this id that Windows still keeps.
pub fn of_app(app_id: &str) -> Vec<Toast> {
    let all = ToastNotificationManager::History()
        .and_then(|h| h.GetHistoryWithId(&HSTRING::from(app_id)));
    let Ok(all) = all else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|t| read(&t.Content().ok()?).ok())
        .collect()
}

/// The class an app is called through.
fn activator(app_id: &str) -> Option<GUID> {
    let item = crate::wide(&format!("shell:AppsFolder\\{app_id}"));
    // SAFETY: COM is initialized on this thread; a NUL-terminated name that outlives the call.
    let of_shortcut = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem2>(PCWSTR(item.as_ptr()), None)
            .and_then(|i| i.GetCLSID(&PKEY_AppUserModel_ToastActivatorCLSID))
            .ok()
    };
    of_shortcut.filter(|g| *g != GUID::zeroed()).or_else(|| {
        let key = format!(r"Software\Classes\AppUserModelId\{app_id}");
        let text = crate::sysinfo::reg_string(HKEY_CURRENT_USER, &key, "CustomActivator")?;
        GUID::try_from(text.trim().trim_matches(['{', '}'])).ok()
    })
}

/// Does what a click does. `false`: it is not known how, and the app itself may be opened.
pub fn does(app_id: &str, what: &Does) -> crate::Result<bool> {
    match what {
        Does::Goes => Ok(true),
        Does::Address(a) => crate::shell::open(a).map(|()| true),
        Does::App(words) => {
            let Some(class) = activator(app_id) else {
                return Ok(false);
            };
            let (id, words) = (crate::wide(app_id), crate::wide(words));
            // SAFETY: COM is initialized on this thread; the app's own class, in a process of
            // its own; both strings are NUL-terminated and outlive the call; no inputs.
            unsafe {
                let app: INotificationActivationCallback =
                    CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER)?;
                let _ = CoAllowSetForegroundWindow(&app, None);
                app.Activate(PCWSTR(id.as_ptr()), PCWSTR(words.as_ptr()), &[])?;
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(xml: &str) -> Toast {
        let _com = crate::com::init_mta();
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(xml)).unwrap();
        read(&doc).unwrap()
    }

    #[test]
    fn a_toast_tells_what_it_does() {
        let t = toast(
            r#"<toast launch="open=7"><visual><binding template="ToastGeneric">
            <text>Anna</text><text>Hi</text><text> there </text>
            <image placement="appLogoOverride" src="file:///C:/Users/A%20B/face.png"/>
            </binding></visual><actions>
            <action content="Call back" arguments="call=7"/>
            <action content="Map" activationType="protocol" arguments="bingmaps:?q=x"/>
            <action content="Later" activationType="system" arguments="snooze"/>
            <action content="" activationType="system" arguments="dismiss"/>
            </actions></toast>"#,
        );
        assert_eq!((t.title.as_str(), t.body.as_str()), ("Anna", "Hi\nthere"));
        assert_eq!(t.click, Some(Does::App("open=7".into())));
        let does: Vec<_> = t.buttons.iter().map(|b| b.does.clone()).collect();
        assert_eq!(
            does,
            [
                Does::App("call=7".into()),
                Does::Address("bingmaps:?q=x".into())
            ]
        );
        assert_eq!(t.picture, Some(PathBuf::from(r"C:\Users\A B\face.png")));
    }

    #[test]
    fn addresses_are_checked_and_answers_left_to_the_app() {
        let t = toast(
            r#"<toast activationType="protocol" launch="https://example.com/a">
            <visual><binding template="ToastGeneric"><text>x</text>
            <image src="https://example.com/p.png"/></binding></visual>
            <actions><input id="r" type="text"/><action content="Send" arguments="s"/></actions>
            </toast>"#,
        );
        assert_eq!(t.click, Some(Does::Address("https://example.com/a".into())));
        assert!(t.buttons.is_empty() && t.picture.is_none());
        assert_eq!(address(r"C:\Windows\x.exe"), None);
        assert_eq!(address("file:///C:/x.exe"), None);
        assert_eq!(address("no address"), None);
        assert_eq!(file_of(r"\\server\share\p.png"), None);
    }
}
