//! The notifications Windows holds for the user (its notification center): reading them,
//! removing them, and hearing that they changed. Uses the user notification listener, which
//! Windows lets the user turn off for apps (Settings, Privacy, Notifications).
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.management.usernotificationlistener>
//! - <https://learn.microsoft.com/en-us/windows/apps/design/shell/tiles-and-notifications/notification-listener>
//!
//! Calls block (they wait for the notification service): use them on worker threads with a
//! multithreaded apartment. What notifications say stays on this PC: it is only shown.

use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::core::HSTRING;

/// One notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    /// The app's AppUserModelID: `shell:AppsFolder\<id>` is the app; empty when unknown.
    pub app_id: String,
    pub title: String,
    pub body: String,
    /// When it arrived, as a file time (100 ns since 1601, UTC).
    pub time: u64,
    /// What it does when it is clicked ([`attach`]).
    pub toast: Option<crate::toast::Toast>,
}

/// Finds out what the notifications do, as far as their apps' history tells.
pub fn attach(notes: &mut [Note]) {
    let mut apps: Vec<String> = notes.iter().map(|n| n.app_id.clone()).collect();
    apps.sort();
    apps.dedup();
    for app in apps.iter().filter(|a| !a.is_empty()) {
        let toasts = crate::toast::of_app(app);
        for n in notes.iter_mut().filter(|n| n.app_id == *app) {
            let same = |t: &&crate::toast::Toast| t.title == n.title && t.body == n.body;
            n.toast = toasts.iter().find(same).cloned();
        }
    }
}

/// The notifications, newest first. `Ok(None)`: the user or their organization does not let
/// apps read notifications.
pub fn list() -> crate::Result<Option<Vec<Note>>> {
    let listener = UserNotificationListener::Current()?;
    if listener.GetAccessStatus()? != UserNotificationListenerAccessStatus::Allowed {
        return Ok(None);
    }
    let mut v: Vec<Note> = listener
        .GetNotificationsAsync(NotificationKinds::Toast)?
        .join()?
        .into_iter()
        .filter_map(|n| read(&n).ok())
        .collect();
    v.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
    Ok(Some(v))
}

fn read(n: &UserNotification) -> crate::Result<Note> {
    // Some senders are not apps Windows knows; their notification still shows.
    let (app, app_id) = n
        .AppInfo()
        .map(|a| {
            let name = a.DisplayInfo().and_then(|d| d.DisplayName());
            (
                name.map(|s| s.to_string_lossy()).unwrap_or_default(),
                a.AppUserModelId()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let texts: Vec<String> = n
        .Notification()?
        .Visual()?
        .GetBinding(&KnownNotificationBindings::ToastGeneric()?)
        .and_then(|b| b.GetTextElements())
        .map(|t| {
            t.into_iter()
                .filter_map(|e| e.Text().ok())
                .map(|s: HSTRING| s.to_string_lossy().trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut texts = texts.into_iter();
    Ok(Note {
        id: n.Id()?,
        app,
        app_id,
        title: texts.next().unwrap_or_default(),
        body: texts.collect::<Vec<_>>().join("\n"),
        time: n.CreationTime()?.universal_time.max(0) as u64,
        toast: None,
    })
}

/// Asks Windows to let this program read notifications (Windows may ask the user).
pub fn ask() -> crate::Result<bool> {
    let status = UserNotificationListener::Current()?
        .RequestAccessAsync()?
        .join()?;
    Ok(status == UserNotificationListenerAccessStatus::Allowed)
}

/// Removes one notification.
pub fn remove(id: u32) -> crate::Result<()> {
    UserNotificationListener::Current()?.RemoveNotification(id)
}

/// Removes every notification.
pub fn clear() -> crate::Result<()> {
    UserNotificationListener::Current()?.ClearNotifications()
}

/// Runs `f` (on a thread of Windows') whenever a notification arrives or goes. Fails where
/// Windows gives this only to packaged apps.
pub fn on_change(f: impl Fn() + Send + Sync + 'static) -> crate::Result<()> {
    use windows::Foundation::TypedEventHandler;
    UserNotificationListener::Current()?.NotificationChanged(&TypedEventHandler::new(
        move |_, _| {
            f();
            Ok(())
        },
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints how many there are, never what they say.
    #[test]
    #[ignore = "reads this machine's notifications"]
    fn reads_notifications() {
        let _com = crate::com::init_mta();
        let v = list().unwrap();
        println!("{:?} notifications", v.as_ref().map(Vec::len));
        for n in v.iter().flatten() {
            println!(
                "title {} chars, body {} chars, app named: {}, app id: {}, time {}",
                n.title.len(),
                n.body.len(),
                !n.app.is_empty(),
                !n.app_id.is_empty(),
                n.time > 0
            );
        }
        println!("event: {:?}", on_change(|| ()));
    }
}
