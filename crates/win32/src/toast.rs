//! What a notification does when it, or a button on it, is clicked.
//!
//! The listener (`crate::notify`) tells what notifications say, not what they do. But the
//! toasts an app sent are kept in its history, as the XML the app made them of, and the
//! history can be read: there are the launch arguments, the buttons, the boxes to answer in
//! and the choices (`<input>`), and the picture. (Windows gives a program without a package
//! the history of any other; a packaged app's it may refuse.)
//!
//! Clicking then does what Windows does: an address (`activationType="protocol"`) is opened,
//! and an app that registered an activator (the property `System.AppUserModel
//! .ToastActivatorCLSID` of its shortcut, `CustomActivator` in the registry, or a packaged
//! desktop program's `ToastNotificationActivation` in its manifest) is called through
//! `INotificationActivationCallback`, with what was typed and chosen; foreground and
//! background buttons alike, as Windows does for such apps. Store apps that are no desktop
//! programs are activated by Explorer's shell alone, and apps without an activator only hear
//! of clicks Windows' shell passes to their running process: for those only the app itself
//! can be opened, and their buttons are left out ([`usable`]). Windows' own Snooze and
//! Dismiss (`activationType="system"`) are the caller's.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.toastnotificationhistory.gethistory>
//! - <https://learn.microsoft.com/en-us/uwp/schemas/tiles/toastschema/schema-root>
//! - <https://learn.microsoft.com/en-us/uwp/schemas/tiles/toastschema/element-action>
//! - <https://learn.microsoft.com/en-us/uwp/schemas/tiles/toastschema/element-input>
//! - <https://learn.microsoft.com/en-us/windows/apps/develop/notifications/app-notifications/app-notifications-content>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/notificationactivationcallback/nn-notificationactivationcallback-inotificationactivationcallback>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/notificationactivationcallback/ns-notificationactivationcallback-notification_user_input_data>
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
use windows::Win32::UI::Notifications::{
    INotificationActivationCallback, NOTIFICATION_USER_INPUT_DATA,
};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

/// What a click does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Does {
    /// Opens this address.
    Address(String),
    /// Calls the app with these words, and what was typed and chosen in the notification.
    App(String),
    /// The notification goes.
    Goes,
    /// It comes again later: after the minutes chosen in the input with this id (the ids of
    /// its choices are minutes), or after [`SNOOZE_MINUTES`].
    Snooze(Option<String>),
}

/// How long a notification is put off when its app does not say. Windows' own interval is not
/// documented; this is CrowShell's.
pub const SNOOZE_MINUTES: u32 = 5;

/// The minutes a snooze lasts, from the id of the choice made (`"15"`). (Pure; unit tested.)
pub fn snooze_minutes(chosen: Option<&str>) -> u32 {
    let m = chosen.and_then(|c| c.trim().parse::<u32>().ok());
    m.filter(|m| (1..=7 * 24 * 60).contains(m))
        .unwrap_or(SNOOZE_MINUTES)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub text: String,
    pub does: Does,
    /// The input it stands beside (`hint-inputId`): a text box it sends, or the choice of
    /// how long a snooze lasts.
    pub input: Option<String>,
}

/// What an input of a notification is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A line of text, and what shows in it while it is empty.
    Text { hint: String },
    /// One of these: ids and what they say.
    Choice(Vec<(String, String)>),
}

/// A text box or a choice in a notification (`<input>`): what is typed or chosen in it goes
/// to the app by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub id: String,
    /// Above it, where the app gave one.
    pub title: String,
    pub kind: Kind,
    /// What is in it at first: the text, or the id of the choice.
    pub default: String,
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
    pub inputs: Vec<Input>,
    /// A picture of it, when that is a file.
    pub picture: Option<PathBuf>,
}

/// Windows shows no more of each (buttons with those of the menu).
const MAX_BUTTONS: usize = 5;
const MAX_INPUTS: usize = 5;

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

fn children(e: &XmlElement, name: &str) -> Vec<XmlElement> {
    e.GetElementsByTagName(&HSTRING::from(name))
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

fn input(e: &XmlElement) -> Option<Input> {
    let id = attribute(e, "id");
    if id.is_empty() {
        return None;
    }
    let kind = match attribute(e, "type").as_str() {
        "text" => Kind::Text {
            hint: attribute(e, "placeHolderContent"),
        },
        "selection" => {
            let all = children(e, "selection").into_iter();
            let all = all.map(|s| (attribute(&s, "id"), attribute(&s, "content")));
            let all: Vec<_> = all.filter(|(id, _)| !id.is_empty()).collect();
            if all.is_empty() {
                return None;
            }
            Kind::Choice(all)
        }
        _ => return None,
    };
    let mut default = attribute(e, "defaultInput");
    if let Kind::Choice(all) = &kind
        && !all.iter().any(|(id, _)| *id == default)
    {
        default = all[0].0.clone();
    }
    Some(Input {
        id,
        title: attribute(e, "title"),
        kind,
        default,
    })
}

fn button(a: &XmlElement) -> Option<Button> {
    let words = attribute(a, "arguments");
    let does = match attribute(a, "activationType").as_str() {
        "protocol" => Does::Address(address(&words)?),
        "system" if words == "dismiss" => Does::Goes,
        "system" if words == "snooze" => {
            Does::Snooze(Some(attribute(a, "hint-inputId")).filter(|i| !i.is_empty()))
        }
        "system" => return None,
        _ => Does::App(words),
    };
    // Buttons that are only a picture have their name as a tip.
    let mut text = attribute(a, "content").trim().to_string();
    if text.is_empty() {
        text = attribute(a, "hint-toolTip").trim().to_string();
    }
    if text.is_empty() {
        // Windows' own words for its own buttons.
        text = match does {
            Does::Goes => "Dismiss".into(),
            Does::Snooze(_) => "Snooze".into(),
            _ => return None,
        };
    }
    let input = Some(attribute(a, "hint-inputId")).filter(|i| !i.is_empty());
    Some(Button { text, does, input })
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
    // Those of the menu are buttons as well, as Windows showed them before it had the menu.
    let buttons = elements(doc, "action").into_iter();
    let buttons = buttons.filter_map(|a| button(&a));
    let buttons = buttons.take(MAX_BUTTONS).collect();
    let inputs = elements(doc, "input").into_iter();
    let inputs = inputs.filter_map(|i| input(&i));
    let inputs = inputs.take(MAX_INPUTS).collect();
    let picture = elements(doc, "image")
        .iter()
        .find_map(|i| file_of(&attribute(i, "src")));
    Ok(Toast {
        title: texts.next().unwrap_or_default(),
        body: texts.collect::<Vec<_>>().join("\n"),
        click,
        buttons,
        inputs,
        picture,
    })
}

/// What of a toast can be done here: an app that can't be called (no activator, or a Store
/// app whose activation is Explorer's) loses the buttons that call it, and the inputs only
/// those would have sent. Addresses, dismissing and snoozing stay. (Pure; unit tested.)
pub fn usable(mut t: Toast, callable: bool) -> Toast {
    t.buttons
        .retain(|b| callable || !matches!(b.does, Does::App(_)));
    let calls = t.buttons.iter().any(|b| matches!(b.does, Does::App(_)));
    let snoozes = |id: &str| {
        let mut b = t.buttons.iter();
        b.any(|b| b.does == Does::Snooze(Some(id.to_string())))
    };
    let keep: Vec<bool> = t
        .inputs
        .iter()
        .map(|i| match i.kind {
            Kind::Text { .. } => calls,
            Kind::Choice(_) => calls || snoozes(&i.id),
        })
        .collect();
    let mut keep = keep.into_iter();
    t.inputs.retain(|_| keep.next().unwrap_or(false));
    // A button beside an input that went is a button of the row.
    let ids: Vec<String> = t.inputs.iter().map(|i| i.id.clone()).collect();
    for b in &mut t.buttons {
        if b.input.as_ref().is_some_and(|i| !ids.contains(i)) {
            b.input = None;
            if let Does::Snooze(of) = &mut b.does {
                *of = None;
            }
        }
    }
    t
}

/// Whether the app with this id can be called by what it put in its notifications
/// ([`Does::App`]): it registered an activator, and is no Store app whose activation is
/// Explorer's. Asks Windows: worker threads with COM.
pub fn callable(app_id: &str) -> bool {
    activator(app_id).is_some()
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
    let guid = |text: &str| GUID::try_from(text.trim().trim_matches(['{', '}'])).ok();
    // A Store app says in its manifest; one that is no desktop program is called by Windows'
    // shell alone.
    if app_id.contains('!')
        && let Some((desktop, class)) = crate::storeapps::toast_activator(app_id)
    {
        return class.filter(|_| desktop).and_then(|c| guid(&c));
    }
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
        guid(&text)
    })
}

/// Does what a click does, with what was typed and chosen in the notification (`inputs`: ids
/// and values). `false`: it is not known how, and the app itself may be opened. Snoozing is
/// the caller's.
pub fn does(app_id: &str, what: &Does, inputs: &[(String, String)]) -> crate::Result<bool> {
    match what {
        Does::Goes | Does::Snooze(_) => Ok(true),
        Does::Address(a) => crate::shell::open(a).map(|()| true),
        Does::App(words) => {
            let Some(class) = activator(app_id) else {
                return Ok(false);
            };
            let (id, words) = (crate::wide(app_id), crate::wide(words));
            let texts: Vec<(Vec<u16>, Vec<u16>)> = inputs
                .iter()
                .map(|(k, v)| (crate::wide(k), crate::wide(v)))
                .collect();
            let data: Vec<NOTIFICATION_USER_INPUT_DATA> = texts
                .iter()
                .map(|(k, v)| NOTIFICATION_USER_INPUT_DATA {
                    Key: PCWSTR(k.as_ptr()),
                    Value: PCWSTR(v.as_ptr()),
                })
                .collect();
            // SAFETY: COM is initialized on this thread; the app's own class, in a process of
            // its own; every string is NUL-terminated and, with `data`, outlives the call.
            unsafe {
                let app: INotificationActivationCallback =
                    CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER)?;
                let _ = CoAllowSetForegroundWindow(&app, None);
                app.Activate(PCWSTR(id.as_ptr()), PCWSTR(words.as_ptr()), &data)?;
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

    fn app(words: &str) -> Does {
        Does::App(words.into())
    }

    fn texts(t: &Toast) -> Vec<&str> {
        t.buttons.iter().map(|b| b.text.as_str()).collect()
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
            <action content="Mute for an hour" arguments="mute" placement="contextMenu"/>
            <action content="Sixth" arguments="6"/>
            <action content="Odd" activationType="system" arguments="other"/>
            </actions></toast>"#,
        );
        assert_eq!((t.title.as_str(), t.body.as_str()), ("Anna", "Hi\nthere"));
        assert_eq!(t.click, Some(app("open=7")));
        let does: Vec<_> = t.buttons.iter().map(|b| b.does.clone()).collect();
        assert_eq!(
            does,
            [
                app("call=7"),
                Does::Address("bingmaps:?q=x".into()),
                Does::Snooze(None),
                Does::Goes,
                app("mute"),
            ]
        );
        // Windows' own buttons have Windows' words; those of the menu are buttons too.
        assert_eq!(
            texts(&t),
            ["Call back", "Map", "Later", "Dismiss", "Mute for an hour"]
        );
        assert!(t.inputs.is_empty());
        assert_eq!(t.picture, Some(PathBuf::from(r"C:\Users\A B\face.png")));
    }

    #[test]
    fn addresses_are_checked() {
        let t = toast(
            r#"<toast activationType="protocol" launch="https://example.com/a">
            <visual><binding template="ToastGeneric"><text>x</text>
            <image src="https://example.com/p.png"/></binding></visual>
            <actions><action content="Bad" activationType="protocol" arguments="C:\x.exe"/>
            </actions></toast>"#,
        );
        assert_eq!(t.click, Some(Does::Address("https://example.com/a".into())));
        assert!(t.buttons.is_empty() && t.picture.is_none());
        assert_eq!(address(r"C:\Windows\x.exe"), None);
        assert_eq!(address("file:///C:/x.exe"), None);
        assert_eq!(address("no address"), None);
        assert_eq!(file_of(r"\\server\share\p.png"), None);
    }

    /// Shaped after a chat message of Microsoft Teams (a desktop program in a package, called
    /// through its activator): a box to answer in, and the button that sends it beside it.
    const TEAMS: &str = r#"<toast launch="{&quot;type&quot;:&quot;chat&quot;,&quot;threadId&quot;:&quot;19:a1b2@thread.v2&quot;}" displayTimestamp="2026-12-12T09:41:00Z">
      <visual><binding template="ToastGeneric">
        <text hint-maxLines="1">Anna Berg</text>
        <text>Can you send me the slides before the meeting?</text>
        <image placement="appLogoOverride" hint-crop="circle" src="C:\Users\me\AppData\Local\Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams\avatars\a1.png"/>
      </binding></visual>
      <actions>
        <input id="reply" type="text" placeHolderContent="Type a reply"/>
        <action content="Send" arguments="{&quot;action&quot;:&quot;reply&quot;,&quot;threadId&quot;:&quot;19:a1b2@thread.v2&quot;}" activationType="background" hint-inputId="reply" imageUri="ms-appx:///Assets/send.png"/>
        <action content="Like" arguments="{&quot;action&quot;:&quot;like&quot;}" activationType="background"/>
      </actions>
      <audio silent="true"/>
    </toast>"#;

    /// Shaped after a reminder of Outlook: how long to put it off, Snooze and Dismiss, and a
    /// link to the meeting.
    const OUTLOOK: &str = r#"<toast scenario="reminder" launch="action=open&amp;id=AAMkAD">
      <visual><binding template="ToastGeneric">
        <text>Weekly sync</text><text>10:30 - 11:00</text><text>Room 4.12</text>
      </binding></visual>
      <actions>
        <input id="snoozeTime" type="selection" defaultInput="15" title="Remind me in">
          <selection id="5" content="5 minutes"/>
          <selection id="15" content="15 minutes"/>
          <selection id="60" content="1 hour"/>
        </input>
        <action content="Join" activationType="protocol" arguments="msteams:/l/meetup-join/19%3ameeting_x"/>
        <action content="" activationType="system" arguments="snooze" hint-inputId="snoozeTime"/>
        <action content="" activationType="system" arguments="dismiss"/>
      </actions>
    </toast>"#;

    /// Shaped after a mail of Outlook: buttons that work in the background, no input.
    const MAIL: &str = r#"<toast launch="mail?id=42" activationType="foreground">
      <visual><binding template="ToastGeneric">
        <text>Crow Weekly</text><text>Three new nests near the mill</text>
        <text placement="attribution">via crows@example.com</text>
      </binding></visual>
      <actions>
        <action content="Flag" arguments="flag?id=42" activationType="background"/>
        <action content="Delete" arguments="delete?id=42" activationType="background" hint-buttonStyle="Critical"/>
        <action content="Mark as read" arguments="read?id=42" activationType="background"/>
      </actions>
    </toast>"#;

    /// Shaped after Discord's (an Electron program): a click opens its address, no buttons.
    const DISCORD: &str = r#"<toast activationType="protocol" launch="discord://-/channels/81384788765712384/381871767846780928">
      <visual><binding template="ToastGeneric">
        <text>crow (#general, Nests)</text><text>look at this one</text>
        <image placement="appLogoOverride" src="file:///C:/Users/me/AppData/Local/Temp/discord-avatar.png"/>
      </binding></visual>
    </toast>"#;

    #[test]
    fn a_chat_has_a_box_to_answer_in() {
        let t = toast(TEAMS);
        assert_eq!(t.title, "Anna Berg");
        assert!(matches!(&t.click, Some(Does::App(w)) if w.contains("19:a1b2")));
        assert_eq!(
            t.inputs,
            [Input {
                id: "reply".into(),
                title: String::new(),
                kind: Kind::Text {
                    hint: "Type a reply".into()
                },
                default: String::new(),
            }]
        );
        assert_eq!(texts(&t), ["Send", "Like"]);
        assert_eq!(t.buttons[0].input.as_deref(), Some("reply"));
        assert!(matches!(&t.buttons[0].does, Does::App(w) if w.contains("reply")));
        // Called through its activator: all stays.
        assert_eq!(usable(t.clone(), true), t);
        // Not: only the click on it, which opens the app.
        let not = usable(t.clone(), false);
        assert!(not.buttons.is_empty() && not.inputs.is_empty());
        assert_eq!(not.click, t.click);
    }

    #[test]
    fn a_reminder_snoozes_for_the_time_chosen() {
        let t = toast(OUTLOOK);
        assert_eq!(texts(&t), ["Join", "Snooze", "Dismiss"]);
        let id = Some("snoozeTime".to_string());
        assert_eq!(t.buttons[1].does, Does::Snooze(id.clone()));
        assert_eq!(t.buttons[1].input, id);
        let Kind::Choice(all) = &t.inputs[0].kind else {
            panic!("{:?}", t.inputs);
        };
        assert_eq!(all.len(), 3);
        assert_eq!(
            (t.inputs[0].title.as_str(), t.inputs[0].default.as_str()),
            ("Remind me in", "15")
        );
        // Snoozing is CrowShell's, so the choice stays where the app can't be called.
        assert_eq!(usable(t.clone(), false), t);
        assert_eq!(snooze_minutes(Some("60")), 60);
        assert_eq!(snooze_minutes(Some("0")), SNOOZE_MINUTES);
        assert_eq!(snooze_minutes(Some("soon")), SNOOZE_MINUTES);
        assert_eq!(snooze_minutes(None), SNOOZE_MINUTES);
    }

    #[test]
    fn buttons_of_an_app_that_cant_be_called_go() {
        let t = toast(MAIL);
        assert_eq!(texts(&t), ["Flag", "Delete", "Mark as read"]);
        assert_eq!(
            t.body,
            "Three new nests near the mill\nvia crows@example.com"
        );
        assert!(usable(t, false).buttons.is_empty());
        let t = toast(DISCORD);
        let link = "discord://-/channels/81384788765712384/381871767846780928";
        assert_eq!(t.click, Some(Does::Address(link.into())));
        assert!(t.buttons.is_empty() && t.inputs.is_empty());
        let face = r"C:\Users\me\AppData\Local\Temp\discord-avatar.png";
        assert_eq!(t.picture, Some(PathBuf::from(face)));
        assert_eq!(usable(t.clone(), false), t);
    }

    #[test]
    fn odd_inputs_are_left_out() {
        let t = toast(
            r#"<toast><visual><binding template="ToastGeneric"><text>x</text></binding></visual>
            <actions>
              <input type="text"/>
              <input id="a" type="selection"/>
              <input id="b" type="selection" defaultInput="nope"><selection id="1" content="One"/></input>
              <input id="c" type="date"/>
              <input id="d" type="text" defaultInput="hello"/>
              <action content="Snooze" activationType="system" arguments="snooze" hint-inputId="gone"/>
              <action content="Go" arguments="go" hint-inputId="d"/>
            </actions></toast>"#,
        );
        let ids: Vec<_> = t.inputs.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["b", "d"]);
        assert_eq!(
            (t.inputs[0].default.as_str(), t.inputs[1].default.as_str()),
            ("1", "hello")
        );
        // Without the app, the choice nobody snoozes with goes, and the snooze is plain.
        let u = usable(t, false);
        assert!(u.inputs.is_empty());
        assert_eq!(u.buttons.len(), 1);
        assert_eq!(
            (u.buttons[0].does.clone(), u.buttons[0].input.clone()),
            (Does::Snooze(None), None)
        );
    }
}
