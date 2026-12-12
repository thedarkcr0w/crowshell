//! What Windows calls its settings and Control Panel's tasks, and where each is here, for the
//! search box: people type what they are used to. The names of Windows' Settings are read from
//! Windows' own list, in the user's language, when something is searched for the first time
//! (`crow_win32::settingslist`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use crow_win32::settingslist::{self, Setting};

use crate::*;

/// What Windows calls something, other words for it (lowercase), and its section here.
pub struct Name {
    pub title: String,
    pub words: String,
    pub section: usize,
}

static READ: OnceLock<Vec<Name>> = OnceLock::new();

/// Reads Windows' list, the first time; the window hears [`page::READY`] when it is there.
pub fn load(win: Option<Win>) {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if BEGUN.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("windows-names".into())
        .spawn(move || {
            let _com = crow_win32::com::init_mta();
            let _ = READ.set(read());
            if let Some(w) = win {
                w.post(page::READY, 0, 0);
            }
        });
}

/// Those that are in CrowShell's Settings.
fn read() -> Vec<Name> {
    settingslist::read()
        .into_iter()
        .filter_map(|s| {
            Some(Name {
                section: section(&s).filter(|n| *n < SECTIONS.len())?,
                title: s.title,
                words: s.words,
            })
        })
        .collect()
}

/// What was read of Windows' list so far (all of it, or nothing).
pub fn names() -> &'static [Name] {
    READ.get().map_or(&[], Vec::as_slice)
}

/// Where a setting of Windows' is here; `None`: CrowShell has nothing of it, and
/// `docs/settings-coverage.md` says why. (Pure; unit tested.)
pub fn section(s: &Setting) -> Option<usize> {
    let of = |table: &[(&str, usize)], what: &str| {
        let hit = table.iter().find(|(start, _)| what.starts_with(start));
        hit.map(|(_, section)| *section)
    };
    let id = s.id.to_lowercase();
    if let Some(section) = of(SINGLE, &id) {
        return Some(section);
    }
    let here = |p: &String| of(PAGES, &p.to_lowercase());
    s.pages.iter().find_map(here)
}

/// Settings that are not where the rest of their page is (the start of Windows' name of it).
#[rustfmt::skip]
const SINGLE: &[(&str, usize)] = &[
    ("accessibility_keyboard_characterrepeat", SEC_INPUT),
    ("accessibility_keyboard_cursorblink", SEC_ACCESS),
    ("accessibility_mouseclicklock", SEC_INPUT),
    ("accessibility_mousedblclick", SEC_INPUT),
    ("accessibility_mousesnap", SEC_INPUT),
    ("accessibility_mousehide", SEC_POINTERS),
    ("accessibility_useprintscreen", SEC_ACCESS),
    ("accessibility_display_autohide", SEC_DESKTOP),
    ("audio_soundscape", SEC_SOUNDS),
    ("defender_accountprotection", SEC_ACCOUNT),
    ("defender_dynamiclock", SEC_ACCOUNT),
    ("defender_dataencryption", SEC_ENCRYPTION),
    ("defender_devicesecurity", SEC_PRIVACY),
    ("defender_coresecurity", SEC_PRIVACY),
    ("defender_securityprocessor", SEC_PRIVACY),
    ("defender_exploit", SEC_PRIVACY),
    ("defender_appbrowser", SEC_PRIVACY),
    ("defender_smart", SEC_PRIVACY),
    ("defender_firewall", SEC_FIREWALL),
    ("defender_familycenter", SEC_USERS),
    ("defender_healthpage", SEC_TROUBLE),
    ("developer_mode_setting_hidden", SEC_DEVELOPER),
    ("developer_mode_setting_powershell", SEC_DEVELOPER),
    ("display_bluelight", SEC_NIGHT),
    ("display_isrotation", SEC_DISPLAY),
    ("display_multidisplay", SEC_DESKTOP),
    ("gpupreference", SEC_GAMING),
    ("settingspagegpupreference", SEC_GAMING),
    ("holographic", usize::MAX),
    ("notifications_toastsabovelock", SEC_LOCK),
    ("notifications_criticaltoasts", SEC_LOCK),
    ("notifications_windowstip", SEC_PRIVACY),
    ("notifications_scoobe", SEC_PRIVACY),
    ("notifications_signinsuggestions", SEC_PRIVACY),
    ("notifications_allowhmd", usize::MAX),
    ("notifications_systemiconlist", SEC_DOCK),
    ("notifications_onscreen", usize::MAX),
    ("personalize_background", SEC_DESKTOP),
    ("personalize_accountpicture", SEC_ACCOUNT),
    ("personalize_color_colorprevalencetitlebar", SEC_DESKTOP),
    ("personalize_color_accent", SEC_THEMES),
    ("personalize_copilot", usize::MAX),
    ("personalize_font_cleartype", SEC_DISPLAY),
    ("personalize_font_charmap", SEC_ACCESS),
    ("personalize_font_download", SEC_FEATURES),
    ("settingsgrouppersonalizecolorchoose", SEC_THEMES),
    ("power_", SEC_POWER),
    ("privacy_backgroundapps", SEC_BACKGROUND),
    ("remotedesktop", SEC_REMOTE),
    ("settings_developermode_remotedesktop", SEC_REMOTE),
    ("sharedexperiences_drag", usize::MAX),
    ("taskbar_endtask", SEC_DEVELOPER),
    ("vpn", SEC_VPN),
    ("startup_advancedstartup", SEC_RECOVERY),
    ("users_delaylock", SEC_ACCOUNT),
    ("start_storerecentlyopeneditems", SEC_PRIVACY),
    ("workaccess", SEC_ACCOUNT),
    ("storagesense_savelocations", SEC_STORAGE),
    ("connections_network_datausage", SEC_NETWORK),
    ("misc_resetyourpc", SEC_RECOVERY),
    ("activation", SEC_COMPUTER),
    ("pcsystem_getpcname", SEC_COMPUTER),
    ("pcsystem_renamepc", SEC_COMPUTER),
    ("pcsystem_productid", SEC_COMPUTER),
    ("speech_", SEC_SPEECH),
    ("assignedaccess", SEC_USERS),
    ("controlpanel", SEC_TOOLS),
    ("settingspagegroupnetwork", SEC_NETWORK),
    ("settingspagegroupprivacy", SEC_PRIVACY),
    ("groupnetwork", SEC_NETWORK),
    ("groupprivacy", SEC_PRIVACY),
];

/// Pages of Windows' Settings (the start of their names, the first that fits) and parts of
/// Control Panel (their class ids). What is not here CrowShell has nothing of.
#[rustfmt::skip]
const PAGES: &[(&str, usize)] = &[
    ("about", SEC_SYSTEM),
    ("accountsusers", SEC_USERS),
    ("accounts", SEC_ACCOUNT),
    ("activate", SEC_COMPUTER),
    ("advancedapps", SEC_APPS),
    ("advancedsystem", SEC_DEVELOPER),
    ("appupdates", SEC_UPDATE),
    ("appsdefaults", SEC_DEFAULTS),
    ("appsforwebsites", SEC_DEFAULTS),
    ("appsnotifications", SEC_NOTES),
    ("audio", SEC_SOUND),
    ("background", SEC_PERSONAL),
    ("c2d", SEC_FEATURES),
    ("continuum", SEC_FEATURES),
    ("clipboard", SEC_TYPING),
    ("colors", SEC_PERSONAL),
    ("deviceencryption", SEC_ENCRYPTION),
    ("devicescameras", SEC_CAMERAS),
    ("devicesdl", SEC_LIGHTING),
    ("deviceskeyboard", SEC_INPUT),
    ("devicespen", SEC_INPUT),
    ("devicesprinters", SEC_PRINTERS),
    ("devicestouch", SEC_INPUT),
    ("devices", SEC_BLUETOOTH),
    ("easeofaccessmousepointer", SEC_POINTERS),
    ("easeofaccessspeech", SEC_SPEECH),
    ("easeofaccessscreentint", SEC_NIGHT),
    ("easeofaccess", SEC_ACCESS),
    ("findmydevice", SEC_PRIVACY),
    ("flights", SEC_UPDATE),
    ("focus", SEC_NOTES),
    ("fonts", SEC_FONTS),
    ("game", SEC_GAMING),
    ("gaming", SEC_GAMING),
    ("installedapps", SEC_APPS),
    ("lockscreen", SEC_LOCK),
    ("multitasking", SEC_MULTITASK),
    ("networkdialup", SEC_VPN),
    ("networkproxy", SEC_VPN),
    ("networkvpn", SEC_VPN),
    ("networkwifi", SEC_WIFI),
    ("networkworkplace", SEC_ACCOUNT),
    ("network", SEC_NETWORK),
    ("optionalfeatures", SEC_FEATURES),
    ("otherusers", SEC_USERS),
    ("pcsystemautoplay", SEC_AUTOPLAY),
    ("pcsystembluetooth", SEC_BLUETOOTH),
    ("pcsystemdevicesettings", SEC_INPUT),
    ("pcsystemdevices", SEC_PRINTERS),
    ("pcsystemdisplay", SEC_DISPLAY),
    ("passkeys", SEC_PASSWORDS),
    ("personalizationtextinput", SEC_TYPING),
    ("powerandbattery", SEC_POWER),
    ("privacyactivity", SEC_PRIVACY),
    ("privacybackgroundapps", SEC_BACKGROUND),
    ("privacygeneral", SEC_PRIVACY),
    ("privacypersonalization", SEC_PRIVACY),
    ("privacysiuf", SEC_PRIVACY),
    ("privacyspeech", SEC_PRIVACY),
    ("privacy", SEC_PERMISSIONS),
    ("quiethours", SEC_NOTES),
    ("radialcontroller", SEC_INPUT),
    ("rationalizedsearch", SEC_INDEX),
    ("search", SEC_INDEX),
    ("remotedesktop", SEC_REMOTE),
    ("restoredeveloper", SEC_DEVELOPER),
    ("restoremusupdate", SEC_UPDATE),
    ("restoreonebackup", SEC_BACKUP),
    ("restorerestore", SEC_RECOVERY),
    ("resume", SEC_PRIVACY),
    ("sharedexperiences", SEC_PRIVACY),
    ("signinoptions", SEC_ACCOUNT),
    ("speech", SEC_SPEECH),
    ("startup", SEC_STARTUP),
    ("start", SEC_DOCK),
    ("storage", SEC_STORAGE),
    ("systemcomponents", SEC_APPS),
    ("taskbar", SEC_DOCK),
    ("themes", SEC_THEMES),
    ("timeregiondatetime", SEC_TIME),
    ("timeregionkeyboard", SEC_TYPING),
    ("timeregionlanguage", SEC_REGION),
    ("timeregionspelling", SEC_TYPING),
    ("troubleshoot", SEC_TROUBLE),
    ("usb", SEC_CAMERAS),
    ("userintent", SEC_PRIVACY),
    ("video", SEC_GAMING),
    ("windowsdefender", SEC_DEFENDER),
    ("workaccess", SEC_ACCOUNT),
    ("yourfamilygroup", SEC_USERS),
    // Control Panel.
    ("{025a5937", SEC_POWER),
    ("{0df44eaa", SEC_DOCK),
    ("{1206f5f1", SEC_PASSWORDS),
    ("{17cd9488", SEC_DEFAULTS),
    ("{241d7c96", SEC_REMOTE),
    ("{4026492f", SEC_FIREWALL),
    ("{40419485", SEC_TOOLS),
    ("{5ea4f148", SEC_POWER),
    ("{60632754", SEC_USERS),
    ("{62d8ed13", SEC_REGION),
    ("{6c8eec18", SEC_INPUT),
    ("{6dfd7c5c", SEC_DEVELOPER),
    ("{6e6ddbcb", SEC_DEFENDER),
    ("{725be8f7", SEC_INPUT),
    ("{7b81be6a", SEC_APPS),
    ("{80f3f1d5", SEC_INPUT),
    ("{87d66a43", SEC_INDEX),
    ("{8e908fc9", SEC_NETWORK),
    ("{9c60de1e", SEC_AUTOPLAY),
    ("{9c73f5e5", SEC_TOOLS),
    ("{9fe63afd", SEC_RECOVERY),
    ("{a0275511", SEC_STORAGE),
    ("{a3dd4f92", SEC_VPN),
    ("{a8a91a66", SEC_PRINTERS),
    ("{b2c761c6", SEC_DISPLAY),
    ("{bb06c0e4", SEC_COMPUTER),
    ("{bb64f8a7", SEC_PRIVACY),
    ("{bd84b380", SEC_FONTS),
    ("{c555438b", SEC_TOOLS),
    ("{c58c4893", SEC_TROUBLE),
    ("{d17d1d6d", SEC_SPEECH),
    ("{d20ea4e1", SEC_TOOLS),
    ("{d555645e", SEC_ACCESS),
    ("{d9ef8727", SEC_ENCRYPTION),
    ("{ecdb0924", SEC_TOOLS),
    ("{f2ddfc82", SEC_SOUND),
    ("{f6b6e965", SEC_BACKUP),
    ("{f82df8f7", SEC_INPUT),
    ("{f942c606", SEC_STORAGE),
];

/// Control Panel's tasks that Windows' list doesn't have (`shell32`'s own).
#[rustfmt::skip]
pub const TASKS: &[(usize, &[&str])] = &[
    (SEC_ACCESS, &["Accommodate low vision", "Control the computer without the mouse or keyboard",
        "Hear a tone when keys are pressed", "Ignore repeated keystrokes using FilterKeys",
        "Let Windows suggest settings", "Move the pointer with the keypad using MouseKeys",
        "Replace sounds with visual cues", "Turn High Contrast on or off",
        "Turn Magnifier on or off", "Turn On-Screen keyboard on or off",
        "Turn off background images", "Turn off unnecessary animations",
        "Turn on easy access keys", "Use audio description for video",
        "View current accessibility settings"]),
    (SEC_BLUETOOTH, &["Add a Bluetooth device", "Add a device", "Change Bluetooth settings"]),
    (SEC_REGION, &["Add a language", "Change date, time, or number formats",
        "Change input methods", "Change the way dates and lists are displayed",
        "Change the way time is displayed"]),
    (SEC_TIME, &["Add clocks for different time zones", "Set the time and date",
        "Automatically adjust for daylight saving time"]),
    (SEC_SOUND, &["Adjust system volume", "Change sound card settings", "Manage audio devices"]),
    (SEC_PRINTERS, &["Advanced printer setup", "Change default printer",
        "Scan a document or picture", "View devices and printers", "View scanners and cameras"]),
    (SEC_REMOTE, &["Allow remote access to your computer", "Launch remote assistance",
        "Select users who can use remote desktop"]),
    (SEC_DOCK, &["Auto-hide the taskbar", "Customize the taskbar", "Lock or unlock the taskbar",
        "Group similar windows on the taskbar", "Navigation properties",
        "What happened to the Quick Launch toolbar?"]),
    (SEC_BACKUP, &["Backup and Restore (Windows 7)", "Restore files from backup",
        "Restore data, files, or computer from backup (Windows 7)",
        "Save backup copies of your files with File History"]),
    (SEC_FONTS, &["Change Font Settings", "Preview, delete, or show and hide fonts",
        "View installed fonts"]),
    (SEC_POWER, &["Change PC wakeup settings", "Change battery settings",
        "Change power-saving settings", "Change what the power buttons do",
        "Change when the computer sleeps", "Choose when to turn off display",
        "Adjust commonly used mobility settings"]),
    (SEC_USERS, &["Change account type", "Create an account", "Create standard user account",
        "Give administrative rights to a domain user", "Give other users access to this computer",
        "Make changes to accounts", "Remove user accounts"]),
    (SEC_ACCOUNT, &["How to change your Windows password"]),
    (SEC_AUTOPLAY, &["Change default settings for media or devices"]),
    (SEC_POINTERS, &["Change how the mouse pointer looks",
        "Make it easier to see the mouse pointer"]),
    (SEC_INPUT, &["Change how your keyboard works", "Change how your mouse works",
        "Change mouse click settings", "Change mouse settings", "Change mouse wheel settings",
        "Change multi-touch gesture settings", "Change tablet pen settings",
        "Customize the mouse buttons"]),
    (SEC_PERMISSIONS, &["Change location settings"]),
    (SEC_APPS, &["Change or remove a program", "Uninstall a program", "Get programs",
        "How to install a program", "Show which programs are installed on your computer"]),
    (SEC_SPEECH, &["Change the Narrator voice"]),
    (SEC_DEFAULTS, &["Change the file type associated with a file extension"]),
    (SEC_SYSTEM, &["Check processor speed", "View amount of RAM and processor speed",
        "Show which operating system your computer is running"]),
    (SEC_DISPLAY, &["Choose the order of how your screen rotates"]),
    (SEC_COMPUTER, &["Configure advanced user profile properties", "Join a domain",
        "How to change the size of virtual memory", "Rename this computer",
        "See the name of this computer", "Get more features with a new edition of Windows"]),
    (SEC_VPN, &["Configure proxy server", "Delete browsing history and cookies",
        "Set up a dial-up connection", "Set up a virtual private network (VPN) connection",
        "Set up a connection or network"]),
    (SEC_WIFI, &["Connect to a network"]),
    (SEC_NETWORK, &["Connect to the Internet", "Identify and repair network problems"]),
    (SEC_TROUBLE, &["Find and fix audio playback problems",
        "Find and fix audio recording problems", "Find and fix networking and connection problems",
        "Find and fix printing problems", "Find and fix problems",
        "Find and fix windows update problems", "Troubleshoot common computer problems",
        "Troubleshooting History"]),
    (SEC_STORAGE, &["Free up disk space", "Free up disk space by deleting unnecessary files"]),
    (SEC_PRIVACY, &["Review your computer's status",
        "View recommended actions to keep Windows running smoothly"]),
    (SEC_TOOLS, &["Manage disk space used by your offline files", "Schedule tasks",
        "Set up ODBC data sources", "Set up iSCSI initiator", "Task Manager", "View event logs",
        "View local services"]),
    (SEC_OLD, &["Run programs made for previous versions of Windows"]),
    (SEC_STARTUP, &["See which processes start up automatically when you start Windows"]),
    (SEC_DEVELOPER, &["Show hidden files and folders", "Show or hide file extensions"]),
    (SEC_UPDATE, &["View installed updates"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str, page: &str) -> Option<usize> {
        section(&Setting {
            id: id.into(),
            pages: vec![page.into()],
            title: String::new(),
            words: String::new(),
        })
    }

    #[test]
    fn settings_are_where_they_are_here() {
        assert_eq!(at("Audio_ManageAll", "Audio"), Some(SEC_SOUND));
        assert_eq!(
            at("Display_MainMonitor", "PCSystemDisplay"),
            Some(SEC_DISPLAY)
        );
        assert_eq!(at("Start_ShowMostUsedApps", "Start"), Some(SEC_DOCK));
        assert_eq!(
            at("Start_StoreRecentlyOpenedItems", "Start"),
            Some(SEC_PRIVACY)
        );
        assert_eq!(at("x", "Startup"), Some(SEC_STARTUP));
        assert_eq!(at("x", "PrivacyWebcam"), Some(SEC_PERMISSIONS));
        assert_eq!(
            at("x", "{A3DD4F92-658A-410F-84FD-6FBBBEF2FFFE}"),
            Some(SEC_VPN)
        );
        assert_eq!(at("x", "A9"), None);
    }

    /// Every setting Windows lists is found by its own name, or is one that
    /// `docs/settings-coverage.md` says CrowShell has nothing of. Reads only.
    #[test]
    #[ignore]
    fn finds_every_setting_of_windows() {
        let _com = crow_win32::com::init_mta();
        let all = settingslist::read();
        let _ = READ.set(read());
        let mut missing: Vec<&str> = Vec::new();
        for s in &all {
            match section(s).filter(|n| *n < SECTIONS.len()) {
                None => missing.push(&s.title),
                Some(section) => {
                    let found = search::find(&s.title);
                    assert!(
                        found.iter().any(|f| f.section == section),
                        "{} ({})",
                        s.title,
                        s.id
                    );
                }
            }
        }
        println!(
            "{} settings, {} not here: {missing:#?}",
            all.len(),
            missing.len()
        );
    }
}
