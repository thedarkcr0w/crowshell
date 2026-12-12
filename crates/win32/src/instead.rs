//! Which of CrowShell's windows stands in for which of Windows': its Settings' pages
//! (`ms-settings:` links), Control Panel's (`.cpl` files, `control.exe /name`, their class
//! ids), the management consoles (`.msc`), the small programs of System32 and the Store apps
//! that come with it. [`crate::explorerless`] asks here before anything is opened; only
//! [`crate::shell::control_panel`] and [`crate::shell::console`] open Windows' own.
//!
//! - <https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-settings-app>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/controlpanel-canonical-names>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/executing-control-panel-items>

/// A program of CrowShell's and what it is told (a page of its).
pub(crate) type Place = (&'static str, &'static str);

const S: &str = "crowshell-settings.exe";
const M: &str = "crowshell-manage.exe";
const T: &str = "crowshell-tasks.exe";
const F: &str = "crowshell-files.exe";
/// Files' own Folder options, which it shows as a place.
const OPTIONS: &str = "crow:FolderOptions";

/// Windows' Settings pages (after `ms-settings:`; the start is enough, the first that fits)
/// and the page of CrowShell's Settings for each.
#[rustfmt::skip]
const PAGES: &[(&str, &str)] = &[
    ("about", "system"),
    ("activation", "system"),
    ("appsforwebsites", "default-apps"),
    ("apps-volume", "sound"),
    ("appsfeatures", "apps"),
    ("autoplay", "autoplay"),
    ("backup", "backup"),
    ("batterysaver", "power"),
    ("bluetooth", "bluetooth"),
    ("camera", "cameras"),
    ("cortana-windowssearch", "search-index"),
    ("search", "search-index"),
    ("colors", "personalization"),
    ("connecteddevices", "bluetooth"),
    ("crossdevice", "bluetooth"),
    ("dateandtime", "date"),
    ("defaultapps", "default-apps"),
    ("delivery-optimization", "windows-update"),
    ("clipboard", "typing"),
    ("developers", "for-developers"),
    ("deviceencryption", "drive-encryption"),
    ("devices-touch", "mouse"),
    ("disksandvolumes", "storage"),
    ("display-advancedgraphics", "gaming"),
    ("display", "display"),
    ("easeofaccess-audio", "accessibility"),
    ("easeofaccess-mousepointer", "mouse-pointers"),
    ("easeofaccess-speechrecognition", "speech"),
    ("easeofaccess", "accessibility"),
    ("emailandaccounts", "account"),
    ("family-group", "users"),
    ("fonts", "fonts"),
    ("gaming", "gaming"),
    ("installed-apps", "apps"),
    ("keyboard", "language"),
    ("lockscreen", "lock-screen"),
    ("maps", "storage"),
    ("mobile-devices", "bluetooth"),
    ("mousetouchpad", "mouse"),
    ("multitasking", "multitasking"),
    ("network-dialup", "vpn"),
    ("network-proxy", "vpn"),
    ("network-vpn", "vpn"),
    ("network-wifi", "wifi"),
    ("network", "network"),
    ("nightlight", "night-light"),
    ("notifications", "notifications"),
    ("optionalfeatures", "windows-features"),
    ("otherusers", "users"),
    ("pen", "mouse"),
    ("personalization-start", "dock"),
    ("personalization-background", "desktop"),
    ("personalization-colors", "personalization"),
    ("personalization-lighting", "lighting"),
    ("personalization-textinput", "typing"),
    ("personalization", "personalization"),
    ("powersleep", "power"),
    ("printers", "printers"),
    ("privacy-notifications", "notifications"),
    ("privacy-activityhistory", "privacy"),
    ("privacy-feedback", "privacy"),
    ("privacy-general", "privacy"),
    ("privacy-findmydevice", "privacy"),
    ("privacy-speechtyping", "privacy"),
    ("privacy-", "app-permissions"),
    ("privacy", "privacy"),
    ("project", "display"),
    ("quiethours", "notifications"),
    ("quietmoments", "notifications"),
    ("recovery", "recovery"),
    ("region", "language"),
    ("remotedesktop", "remote-desktop"),
    ("savelocations", "storage"),
    ("signinoptions", "account"),
    ("sound", "sound"),
    ("speech", "speech"),
    ("startupapps", "startup"),
    ("storage", "storage"),
    ("surfacehub", "system"),
    ("sync", "backup"),
    ("taskbar", "dock"),
    ("themes", "themes"),
    ("troubleshoot", "troubleshooting"),
    ("typing", "typing"),
    ("devicestyping", "typing"),
    ("devices", "bluetooth"),
    ("defaultbrowsersettings", "default-apps"),
    ("energyrecommendations", "power"),
    ("findmydevice", "privacy"),
    ("screenrotation", "display"),
    ("usb", "cameras"),
    ("videoplayback", "display"),
    ("windowsdefender", "virus-protection"),
    ("windowsupdate", "windows-update"),
    ("workplace", "account"),
    ("yourinfo", "account"),
];

/// Links of other kinds (the start is enough).
#[rustfmt::skip]
const LINKS: &[(&str, Place)] = &[
    ("ms-availablenetworks:", (S, "wifi")),
    ("ms-settings-displays-topology:", (S, "display")),
    ("ms-settings-connectabledevices:", (S, "bluetooth")),
    // Windows Phone's names, which Windows 11 still knows: its Settings, too.
    ("ms-settings-airplanemode:", (S, "network")),
    ("ms-settings-bluetooth:", (S, "bluetooth")),
    ("ms-settings-cellular:", (S, "network")),
    ("ms-settings-emailandaccounts:", (S, "account")),
    ("ms-settings-language:", (S, "language")),
    ("ms-settings-location:", (S, "app-permissions")),
    ("ms-settings-lock:", (S, "lock-screen")),
    ("ms-settings-mobilehotspot:", (S, "network")),
    ("ms-settings-notifications:", (S, "notifications")),
    ("ms-settings-power:", (S, "power")),
    ("ms-settings-privacy:", (S, "privacy")),
    ("ms-settings-proximity:", (S, "bluetooth")),
    ("ms-settings-screenrotation:", (S, "display")),
    ("ms-settings-wifi:", (S, "wifi")),
    ("ms-settings-workplace:", (S, "account")),
    ("ms-contact-support:", (S, "troubleshooting")),
    ("windowsdefender:", (S, "virus-protection")),
    ("ms-calculator:", ("crowshell-calc.exe", "")),
    ("calculator:", ("crowshell-calc.exe", "")),
    ("ms-clock:", ("crowshell-clock.exe", "")),
];

/// What programs, control panels and consoles are called, without `.exe`.
#[rustfmt::skip]
const NAMES: &[(&str, Place)] = &[
    ("appwiz.cpl", (S, "apps")),
    ("bthprops.cpl", (S, "bluetooth")),
    ("desk.cpl", (S, "display")),
    ("firewall.cpl", (S, "firewall")),
    ("hdwwiz.cpl", (M, "devices")),
    ("inetcpl.cpl", (S, "vpn")),
    ("intl.cpl", (S, "language")),
    ("irprops.cpl", (S, "bluetooth")),
    ("joy.cpl", (S, "game-controllers")),
    ("main.cpl", (S, "mouse")),
    ("mmsys.cpl", (S, "sound")),
    ("ncpa.cpl", (S, "network")),
    ("powercfg.cpl", (S, "power")),
    ("sysdm.cpl", (S, "system-properties")),
    ("timedate.cpl", (S, "date")),
    ("wscui.cpl", (S, "privacy")),
    ("compmgmt.msc", (M, "")),
    ("devmgmt.msc", (M, "devices")),
    ("diskmgmt.msc", (M, "disks")),
    ("eventvwr.msc", (M, "events")),
    ("fsmgmt.msc", (S, "sharing")),
    ("lusrmgr.msc", (S, "users")),
    ("printmanagement.msc", (S, "printers")),
    ("services.msc", (T, "services")),
    ("taskschd.msc", (M, "tasks")),
    ("wf.msc", (S, "firewall")),
    ("cleanmgr", (S, "storage")),
    ("colorcpl", (S, "display")),
    ("compmgmtlauncher", (M, "")),
    ("cttune", (S, "display")),
    ("dccw", (S, "display")),
    ("devicepairingwizard", (S, "bluetooth")),
    ("dfrgui", (S, "storage")),
    ("displayswitch", (S, "display")),
    ("eventvwr", (M, "events")),
    ("msconfig", (S, "recovery")),
    ("netplwiz", (S, "users")),
    ("optionalfeatures", (S, "windows-features")),
    ("resmon", (T, "")),
    ("sdclt", (S, "backup")),
    ("sndvol", (S, "sound")),
    ("soundrecorder", ("crowshell-recorder.exe", "")),
    ("systempropertiesadvanced", (S, "system-properties")),
    ("systempropertieshardware", (M, "devices")),
    ("systempropertiesperformance", (S, "system-properties")),
    ("systempropertiesprotection", (S, "recovery")),
    ("systempropertiesremote", (S, "remote-desktop")),
    ("taskmgr", (T, "")),
    ("winver", (S, "about")),
    ("wscui", (S, "privacy")),
    ("systemsettings", (S, "system")),
    ("calc", ("crowshell-calc.exe", "")),
    ("notepad", ("crowshell-notepad.exe", "")),
    ("mspaint", ("crowshell-paint.exe", "")),
    ("wordpad", ("crowshell-write.exe", "")),
    ("write", ("crowshell-write.exe", "")),
    ("regedit", (M, "registry")),
    ("magnify", ("crowshell-magnifier.exe", "")),
    ("osk", ("crowshell-osk.exe", "")),
    ("charmap", ("crowshell-charmap.exe", "")),
    ("fontview", ("crowshell-charmap.exe", "")),
];

/// Control Panel's canonical names (after `/name microsoft.`), what `control.exe` is told
/// besides, and the Store apps and lists of the applications' folder.
#[rustfmt::skip]
const CONTROLS: &[(&str, Place)] = &[
    ("actioncenter", (S, "privacy")),
    ("administrativetools", (M, "")),
    ("autoplay", (S, "autoplay")),
    ("backupandrestore", (S, "backup")),
    ("bitlockerdriveencryption", (S, "drive-encryption")),
    ("bluetoothdevices", (S, "bluetooth")),
    ("colormanagement", (S, "display")),
    ("credentialmanager", (S, "saved-passwords")),
    ("dateandtime", (S, "date")),
    ("defaultprograms", (S, "default-apps")),
    ("devicemanager", (M, "devices")),
    ("devicesandprinters", (S, "printers")),
    ("display", (S, "display")),
    ("easeofaccesscenter", (S, "accessibility")),
    ("filehistory", (S, "backup")),
    ("folderoptions", (F, OPTIONS)),
    ("fonts", (S, "fonts")),
    ("gamecontrollers", (S, "game-controllers")),
    ("indexingoptions", (S, "search-index")),
    ("internetoptions", (S, "vpn")),
    ("keyboard", (S, "mouse")),
    ("language", (S, "language")),
    ("mouse", (S, "mouse")),
    ("networkandsharingcenter", (S, "network")),
    ("notificationareaicons", (S, "dock")),
    ("penandtouch", (S, "mouse")),
    ("performanceinformationandtools", (S, "experience-index")),
    ("personalization", (S, "personalization")),
    ("poweroptions", (S, "power")),
    ("printers", (S, "printers")),
    ("programsandfeatures", (S, "apps")),
    ("recovery", (S, "recovery")),
    ("region", (S, "language")),
    ("remoteappanddesktopconnections", (S, "remote-desktop")),
    ("scannersandcameras", (S, "printers")),
    ("securitycenter", (S, "privacy")),
    ("sound", (S, "sound")),
    ("speechrecognition", (S, "speech")),
    ("storagespaces", (S, "storage")),
    ("system", (S, "system")),
    ("tabletpcsettings", (S, "mouse")),
    ("taskbar", (S, "dock")),
    ("texttospeech", (S, "speech")),
    ("troubleshooting", (S, "troubleshooting")),
    ("useraccounts", (S, "users")),
    ("windowsdefender", (S, "virus-protection")),
    ("windowsfirewall", (S, "firewall")),
    ("windowsupdate", (S, "windows-update")),
    // The old words.
    ("admintools", (M, "")),
    ("color", (S, "personalization")),
    ("date/time", (S, "date")),
    ("desktop", (S, "personalization")),
    ("folders", (F, OPTIONS)),
    ("international", (S, "language")),
    ("netconnections", (S, "network")),
    ("schedtasks", (M, "tasks")),
    ("telephony", (S, "network")),
    ("update", (S, "windows-update")),
    ("userpasswords", (S, "users")),
    ("userpasswords2", (S, "users")),
];

/// Control Panel's class ids, and other names of shell folders.
#[rustfmt::skip]
const FOLDERS: &[(&str, Place)] = &[
    ("{26ee0668-a00a-44d7-9371-beb064c98683}", (S, "system")),
    ("{21ec2020-3aea-1069-a2dd-08002b30309d}", (S, "system")),
    ("{5399e694-6ce5-4d6c-8fce-1d8870fdcba0}", (S, "system")),
    ("{025a5937-a6be-4686-a844-36fe4bec8b6d}", (S, "power")),
    ("{0df44eaa-ff21-4412-828e-260a8728e7f1}", (S, "dock")),
    ("{1206f5f1-0569-412c-8fec-3204630dfb70}", (S, "saved-passwords")),
    ("{17cd9488-1228-4b2f-88ce-4298e93e0966}", (S, "default-apps")),
    ("{2227a280-3aea-1069-a2de-08002b30309d}", (S, "printers")),
    ("{241d7c96-f8bf-4f85-b01f-e2b043341a4b}", (S, "remote-desktop")),
    ("{4026492f-2f69-46b8-b9bf-5654fc07e423}", (S, "firewall")),
    ("{60632754-c523-4b62-b45c-4172da012619}", (S, "users")),
    ("{62d8ed13-c9d0-4ce8-a914-47dd628fb1b0}", (S, "language")),
    ("{6c8eec18-8d75-41b2-a177-8831d59d2d50}", (S, "mouse")),
    ("{6dfd7c5c-2451-11d3-a299-00c04f8ef6af}", (F, OPTIONS)),
    ("{7007acc7-3202-11d1-aad2-00805fc1270e}", (S, "network")),
    ("{725be8f7-668e-4c7b-8f90-46bdb0936430}", (S, "mouse")),
    ("{74246bfc-4c96-11d0-abef-0020af6b0b7a}", (M, "devices")),
    ("{7b81be6a-ce2b-4676-a29e-eb907a5126c5}", (S, "apps")),
    ("{80f3f1d5-feca-45f3-bc32-752c152e456e}", (S, "mouse")),
    ("{87d66a43-7b11-4a28-9811-c86ee395acf7}", (S, "search-index")),
    ("{8e908fc9-becc-40f6-915b-f4ca0e70d03d}", (S, "network")),
    ("{9c60de1e-e5fc-40f4-a487-460851a8d915}", (S, "autoplay")),
    ("{9c73f5e5-7ae7-4e32-a8e8-8d23b85255bf}", (S, "backup")),
    ("{9fe63afd-59cf-4419-9775-abcc3849f861}", (S, "recovery")),
    ("{a3dd4f92-658a-410f-84fd-6fbbbef2fffe}", (S, "vpn")),
    ("{a8a91a66-3a7d-4424-8d24-04e180695c7a}", (S, "printers")),
    ("{b2c761c6-29bc-4f19-9251-e6195265baf1}", (S, "display")),
    ("{b98a2bea-7d42-4558-8bd1-832f41bac6fd}", (S, "backup")),
    ("{bb06c0e4-d293-4f75-8a90-cb05b6477eee}", (S, "system")),
    ("{bb64f8a7-bee7-4e1a-ab8d-7d8273f7fdb6}", (S, "privacy")),
    ("{bd84b380-8ca2-1069-ab1d-08000948f534}", (S, "fonts")),
    ("{c58c4893-3be0-4b45-abb5-a63e4b8c8651}", (S, "troubleshooting")),
    ("{d17d1d6d-cc3f-4815-8fe3-607e7d5d10b3}", (S, "speech")),
    ("{d20ea4e1-3957-11d2-a40b-0c5020524153}", (M, "")),
    ("{d555645e-d4f8-4c29-a827-d93c859c4f2a}", (S, "accessibility")),
    ("{d9ef8727-cac2-4e60-809e-86f80a666c91}", (S, "drive-encryption")),
    ("{e2e7934b-dce5-43c4-9576-7fe4f75e7480}", (S, "date")),
    ("{ed834ed6-4b5a-4bfe-8f11-a626dcb6a921}", (S, "personalization")),
    ("{f2ddfc82-8f12-4cdd-b7dc-d4fe1425aa4d}", (S, "sound")),
    ("{f6b6e965-e9b2-444b-9286-10c9152edbc5}", (S, "backup")),
    ("{f02c1a0d-be21-4350-88b0-7367fc96ef3c}", (S, "sharing")),
    ("{208d2c60-3aea-1069-a2d7-08002b30309d}", (S, "sharing")),
    ("networkplacesfolder", (S, "sharing")),
    ("{f82df8f7-8b9f-442e-a48c-818ea735ff9b}", (S, "mouse")),
    ("{f942c606-0914-47ab-be56-1321b8035096}", (S, "storage")),
    ("controlpanelfolder", (S, "system")),
    ("connectionsfolder", (S, "network")),
    ("fonts", (S, "fonts")),
    ("printersfolder", (S, "printers")),
    ("addnewprogramsfolder", (S, "apps")),
    ("appupdatesfolder", (S, "windows-update")),
    ("changeremoveprogramsfolder", (S, "apps")),
];

/// Lists and Store apps of the applications' folder, by the start of their names. (The ones
/// with numbers are the shell's own names for Windows' shortcuts to its consoles.)
#[rustfmt::skip]
const APPS: &[(&str, Place)] = &[
    ("windows.immersivecontrolpanel_", (S, "system")),
    ("microsoft.windows.controlpanel", (S, "system")),
    ("microsoft.windows.administrativetools", (M, "")),
    ("microsoft.sechealthui_", (S, "virus-protection")),
    ("microsoft.windowscalculator_", ("crowshell-calc.exe", "")),
    ("microsoft.windowsnotepad_", ("crowshell-notepad.exe", "")),
    ("microsoft.paint_", ("crowshell-paint.exe", "")),
    ("microsoft.windowsalarms_", ("crowshell-clock.exe", "")),
    ("microsoft.windowssoundrecorder_", ("crowshell-recorder.exe", "")),
    ("microsoft.windows.photos_", ("crowshell-photos.exe", "")),
    ("microsoft.autogenerated.{8abd94fb-e7d6-84a6-a997-c918edde0ae5}", (M, "")),
    ("microsoft.autogenerated.{bb044bfd-25b7-2faa-22a8-6371a93e0456}", (M, "events")),
    ("microsoft.autogenerated.{c1c6f8ac-40a3-0f5c-146f-65a9dc70bbb4}", (M, "tasks")),
    ("microsoft.autogenerated.{923dd477-5846-686b-a659-0fccd73851a8}", (T, "")),
    ("microsoft.autogenerated.{c804bba7-fa5f-cbf7-8b55-2096e5f972cb}", (T, "")),
];

fn start(table: &[(&str, Place)], what: &str) -> Option<Place> {
    table
        .iter()
        .find(|(n, _)| what.starts_with(n))
        .map(|(_, p)| *p)
}

fn exact(table: &[(&str, Place)], what: &str) -> Option<Place> {
    table.iter().find(|(n, _)| *n == what).map(|(_, p)| *p)
}

/// What of the applications' folder is a part of Windows' own shell, or is listed by Settings
/// ("Windows tools", "Recovery"), by the start of its name.
const SHELLS: &[&str] = &[
    "microsoft.windows.explorer",
    "microsoft.windows.shell.rundialog",
    "microsoft.windows.mediaplayer32",
    "microsoft.windowsterminal_",
    "microsoft.screensketch_",
    "microsoft.zunemusic_",
    "microsoft.zunevideo_",
    "microsoft.microsoftstickynotes_",
    "microsoft.gethelp_",
    "microsoft.getstarted_",
    "microsoft.windowsfeedbackhub_",
    "microsoft.copilot_",
    "microsoft.549981c3f5f10_", // Cortana
    "microsoftwindows.client.webexperience_",
    "microsoftwindows.client.coreai_",
    "microsoftwindows.client.cbs_",
    "microsoft.autogenerated.{bd3f924e-55fb-a1ba-9de6-b50f9f2460ac}", // Local Security Policy
    "microsoft.autogenerated.{8aa47365-b2b3-1961-69eb-f866e376b12f}", // Performance Monitor
];
/// The same, by the names of their files.
const TOOLS: &[&str] = &[
    "comexp.msc",
    "iscsicpl.exe",
    "mdsched.exe",
    "msinfo32.exe",
    "odbcad32.exe",
    "perfmon.exe",
    "perfmon.msc",
    "psr.exe",
    "recoverydrive.exe",
    "secpol.msc",
    "snippingtool.exe",
    "wmplayer.exe",
];

/// Whether an app of the applications' folder is one of Windows' that CrowShell has its own
/// of, or a part of Windows' shell. (Pure; unit tested.)
pub fn stands_for_app(app: &str) -> bool {
    let app = app.to_ascii_lowercase();
    let file = app.split_once("}\\").map(|(_, f)| f);
    SHELLS.iter().any(|s| app.starts_with(s))
        || file.is_some_and(|f| TOOLS.contains(&f))
        || ours(&format!(r"shell:appsfolder\{app}"), "").is_some()
}

/// The pages of CrowShell's Settings that Windows' pages are sent to (for its tests: each must
/// be there).
pub fn settings_pages() -> Vec<&'static str> {
    let places = [LINKS, NAMES, CONTROLS, FOLDERS, APPS].concat();
    let ours = places
        .into_iter()
        .filter(|(_, p)| p.0 == S)
        .map(|(_, p)| p.1);
    PAGES.iter().map(|p| p.1).chain(ours).collect()
}

/// The same of a program's file.
pub fn stands_for_file(path: &str) -> bool {
    let name = path.rsplit('\\').next().unwrap_or(path);
    let name = name.to_ascii_lowercase();
    ours(path, "").is_some()
        || crate::explorerless::is_explorer(path)
        || path.contains('\\') && TOOLS.contains(&name.as_str())
}

/// What stands in for `program` with `args`: one of CrowShell's programs and its command
/// line. (Pure; unit tested.)
pub(crate) fn ours(program: &str, args: &str) -> Option<(&'static str, String)> {
    let told = args.trim();
    // Windows' themes, whose own window is one of its Settings'.
    let file = program.trim().trim_matches('"');
    let lower = file.to_ascii_lowercase();
    let theme = [".theme", ".themepack", ".deskthemepack", ".crowtheme"];
    if lower.contains('\\') && theme.iter().any(|e| lower.ends_with(e)) {
        return Some((S, format!("--theme \"{file}\"")));
    }
    let program = program.trim().trim_matches('"').to_ascii_lowercase();
    let place = |p: Place| Some((p.0, p.1.to_string()));
    if let Some(page) = program.strip_prefix("ms-settings:") {
        let found = PAGES.iter().find(|(p, _)| page.starts_with(p));
        return place((S, found.map_or("system", |f| f.1)));
    }
    if let Some(p) = start(LINKS, &program) {
        return place(p);
    }
    if let Some(app) = program.strip_prefix(r"shell:appsfolder\") {
        if let Some(p) = start(APPS, app) {
            return place(p);
        }
        // A program in a known folder: "{1AC14E77-...}\services.msc" (System32).
        let (_, name) = app.split_once("}\\")?;
        return by_name(name, told);
    }
    let folder = program
        .strip_prefix("shell:::")
        .or_else(|| program.strip_prefix("::"))
        .or_else(|| program.strip_prefix("shell:"));
    if let Some(f) = folder {
        // "::{26EE...}\0\::{7B81...}": the last one is the page.
        let last = f.rsplit("::").next().unwrap_or(f).trim_matches('\\');
        return exact(FOLDERS, last).and_then(place);
    }
    let name = match program.rsplit_once(['\\', '/']) {
        // A program of the same name elsewhere is another program.
        Some((dir, name)) => {
            let windows = [r"\system32", r"\syswow64", r"\sysnative", r"\windows"];
            if !windows.iter().any(|w| dir.ends_with(w)) {
                return None;
            }
            name
        }
        None => &program,
    };
    by_name(name, told)
}

/// The same for a program's, control panel's or console's name.
fn by_name(name: &str, told: &str) -> Option<(&'static str, String)> {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let place = |p: Place| Some((p.0, p.1.to_string()));
    if name == "control" {
        let a = told.trim_matches('"').to_ascii_lowercase();
        if a.contains(".cpl") {
            let cpl = a.split([',', ' ']).next().unwrap_or_default();
            let cpl = cpl.rsplit(['\\', '/']).next().unwrap_or_default();
            // One that a program brought with it is Windows' to open.
            return exact(NAMES, cpl).and_then(place);
        }
        let a = a.strip_prefix("/name").unwrap_or(&a).trim();
        let a = a.strip_prefix("microsoft.").unwrap_or(a);
        let a = a.split([' ', ',']).next().unwrap_or_default();
        return match a {
            "" => place((S, "system")),
            a => exact(CONTROLS, a)
                .or_else(|| start(CONTROLS, a))
                .or(Some((S, "system")))
                .and_then(place),
        };
    }
    let (exe, page) = exact(NAMES, name)?;
    // What they are told matters to those that open files; the registry's editor imports.
    let opens = [
        "crowshell-notepad.exe",
        "crowshell-paint.exe",
        "crowshell-charmap.exe",
        "crowshell-write.exe",
    ];
    let opens = opens.contains(&exe);
    match told {
        "" => place((exe, page)),
        _ if opens && !told.starts_with('/') => Some((exe, told.to_string())),
        _ if name.ends_with(".cpl") || name.ends_with(".msc") => place((exe, page)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(program: &str, args: &str) -> String {
        match ours(program, args) {
            Some((exe, a)) => {
                let exe = exe
                    .trim_start_matches("crowshell-")
                    .trim_end_matches(".exe");
                format!("{exe} {a}").trim().to_string()
            }
            None => "-".into(),
        }
    }

    #[test]
    fn windows_own_apps() {
        for app in [
            "Microsoft.Windows.Explorer",
            "Microsoft.Windows.ControlPanel",
            "Microsoft.AutoGenerated.{923DD477-5846-686B-A659-0FCCD73851A8}",
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\charmap.exe",
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\comexp.msc",
            r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\regedit.exe",
        ] {
            assert!(stands_for_app(app), "{app}");
        }
        for app in [
            "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
            "Microsoft.VisualStudioCode",
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe",
            r"C:\Games\notepad.exe",
            "Brave",
        ] {
            assert!(!stands_for_app(app), "{app}");
        }
        assert!(stands_for_file(r"C:\Windows\system32\taskmgr.exe"));
        assert!(stands_for_file(r"C:\Windows\explorer.exe"));
        assert!(!stands_for_file(r"C:\Program Files\Brave\brave.exe"));
    }

    #[test]
    fn windows_settings_is_ours() {
        for (program, args, want) in [
            ("ms-settings:", "", "settings system"),
            ("ms-settings:sound", "", "settings sound"),
            ("ms-settings:network-vpn", "", "settings vpn"),
            ("ms-settings:network-status", "", "settings network"),
            (
                "ms-settings:privacy-notifications",
                "",
                "settings notifications",
            ),
            ("ms-settings:privacy-webcam", "", "settings app-permissions"),
            ("ms-settings:privacy", "", "settings privacy"),
            (
                "ms-settings:display-advancedgraphics",
                "",
                "settings gaming",
            ),
            ("ms-settings:themes", "", "settings themes"),
            ("ms-settings:devices", "", "settings bluetooth"),
            ("ms-settings:devices-touchpad", "", "settings mouse"),
            (
                "ms-settings:devicestyping-hwkbtextsuggestions",
                "",
                "settings typing",
            ),
            (
                "ms-settings:deviceencryption",
                "",
                "settings drive-encryption",
            ),
            (
                "ms-settings:defaultbrowsersettings",
                "",
                "settings default-apps",
            ),
            (
                "ms-settings:personalization-lighting",
                "",
                "settings lighting",
            ),
            ("ms-settings:anything", "", "settings system"),
            // Windows Phone's names: without Explorer, Windows' Settings never opens.
            ("ms-settings-wifi:", "", "settings wifi"),
            ("MS-Settings-Bluetooth:", "", "settings bluetooth"),
            ("ms-settings-lock:", "", "settings lock-screen"),
            ("ms-settings-airplanemode:", "", "settings network"),
            ("MS-AvailableNetworks:", "", "settings wifi"),
            (
                r"shell:AppsFolder\windows.immersivecontrolpanel_x!y",
                "",
                "settings system",
            ),
            (r"shell:AppsFolder\Some.App_x!App", "", "-"),
        ] {
            assert_eq!(at(program, args), want, "{program} {args}");
        }
    }

    #[test]
    fn control_panel_is_ours() {
        for (program, args, want) in [
            ("control", "", "settings system"),
            (r"C:\Windows\System32\ncpa.cpl", "", "settings network"),
            ("mmsys.cpl", "", "settings sound"),
            ("control.exe", "main.cpl", "settings mouse"),
            ("control", "keyboard", "settings mouse"),
            ("control.exe", "printers", "settings printers"),
            ("control.exe", "ncpa.cpl,,1", "settings network"),
            (
                "control.exe",
                "/name Microsoft.DevicesAndPrinters",
                "settings printers",
            ),
            (
                "control.exe",
                "/name Microsoft.TaskbarAndStartMenu",
                "settings dock",
            ),
            ("control.exe", "/name Microsoft.Anything", "settings system"),
            ("control.exe", r"C:\Program Files\x\Sound.cpl", "-"),
            (
                "shell:::{A8A91A66-3A7D-4424-8D24-04E180695C7A}",
                "",
                "settings printers",
            ),
            (
                r"::{26EE0668-A00A-44D7-9371-BEB064C98683}\0\::{7B81BE6A-CE2B-4676-A29E-EB907A5126C5}",
                "",
                "settings apps",
            ),
            ("shell:ControlPanelFolder", "", "settings system"),
            // Folder options: Files' own page of them, not its first folder.
            ("control.exe", "folders", "files crow:FolderOptions"),
            (
                "control",
                "/name Microsoft.FolderOptions",
                "files crow:FolderOptions",
            ),
            (
                "shell:::{6DFD7C5C-2451-11d3-a299-00C04F8EF6AF}",
                "",
                "files crow:FolderOptions",
            ),
            ("shell:Downloads", "", "-"),
        ] {
            assert_eq!(at(program, args), want, "{program} {args}");
        }
    }

    #[test]
    fn themes_are_ours() {
        let lake = r"C:\My Themes\Lake.DeskThemePack";
        let want = r#"settings --theme "C:\My Themes\Lake.DeskThemePack""#;
        assert_eq!(at(lake, ""), want);
        assert_eq!(at("x.theme", ""), "-");
    }

    #[test]
    fn consoles_and_accessories_are_ours() {
        for (program, args, want) in [
            ("devmgmt.msc", "", "manage devices"),
            (r"C:\WINDOWS\system32\services.msc", "/s", "tasks services"),
            (
                r"shell:AppsFolder\{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\services.msc",
                "",
                "tasks services",
            ),
            ("taskmgr", "", "tasks"),
            (
                "SystemPropertiesAdvanced.exe",
                "",
                "settings system-properties",
            ),
            ("calc.exe", "", "calc"),
            ("notepad", r#""C:\a b.txt""#, r#"notepad "C:\a b.txt""#),
            ("notepad", "/p x.txt", "-"),
            ("regedit", "", "manage registry"),
            ("regedit", "keys.reg", "-"),
            (r"D:\Tools\calc.exe", "", "-"),
            ("gpedit.msc", "", "-"),
            ("mmc.exe", "devmgmt.msc", "-"),
        ] {
            assert_eq!(at(program, args), want, "{program} {args}");
        }
    }

    #[test]
    fn tables_are_plain() {
        let all = [LINKS, NAMES, CONTROLS, FOLDERS, APPS].concat();
        for (n, _) in all {
            assert!(n.is_ascii(), "{n}");
            assert_eq!(n.to_ascii_lowercase(), n);
        }
    }
}
