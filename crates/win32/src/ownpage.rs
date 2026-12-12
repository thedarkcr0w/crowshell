//! Switches of Windows' own Settings that have no function to set them: what its pages write
//! under `HKEY_CURRENT_USER`, and nothing else, is written here too. The names were read in
//! the pages' own programs (`System32\SettingsHandlers_*.dll`) and in the kernel's part that
//! reads them (`win32kbase.sys`); where Microsoft documents one, its page is named.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regsetkeyvaluew>
//! - <https://learn.microsoft.com/en-us/windows/privacy/manage-connections-from-windows-operating-system-components-to-microsoft-services>

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::sysinfo::{reg_dword, reg_string};
use crate::userreg;

/// A number Windows keeps.
#[derive(Clone, Copy, Debug)]
pub struct Own {
    key: &'static str,
    name: &'static str,
    /// What Windows does when there is none.
    or: u32,
    /// Windows keeps it as text.
    text: bool,
    /// Only 1 is on.
    strict: bool,
}

impl Own {
    const fn new(key: &'static str, name: &'static str, or: u32) -> Self {
        Self {
            key,
            name,
            or,
            text: false,
            strict: false,
        }
    }

    const fn strict(self) -> Self {
        Self {
            strict: true,
            ..self
        }
    }

    const fn text(self) -> Self {
        Self { text: true, ..self }
    }

    pub fn get(self) -> u32 {
        let there = match self.text {
            true => reg_string(HKEY_CURRENT_USER, self.key, self.name)
                .and_then(|t| t.trim().parse().ok()),
            false => reg_dword(HKEY_CURRENT_USER, self.key, self.name),
        };
        there.unwrap_or(self.or)
    }

    pub fn on(self) -> bool {
        match self.strict {
            true => self.get() == 1,
            false => self.get() != 0,
        }
    }

    pub fn set(self, v: u32) -> crate::Result<()> {
        match self.text {
            true => userreg::set_text(self.key, self.name, &v.to_string()),
            false => userreg::set_dword(self.key, self.name, v),
        }
    }

    pub fn flip(self) -> crate::Result<()> {
        self.set(u32::from(!self.on()))
    }
}

const TOUCH_KEYBOARD: &str = r"Software\Microsoft\TabletTip\1.7";
const INPUT: &str = r"Software\Microsoft\Input\Settings";
const DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const NOTIFY: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
const DESKTOP: &str = r"Control Panel\Desktop";
const NARRATOR: &str = r"Software\Microsoft\Narrator";
const NARRATOR_HERE: &str = r"Software\Microsoft\Narrator\NoRoam";
const SIGN_IN: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const DEVICES: &str = r"Software\Microsoft\Windows\CurrentVersion\CDP";
const RECORDING: &str = r"Software\Microsoft\Windows\CurrentVersion\GameDVR";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const CAPTIONS: &str = r"Software\Microsoft\Windows\CurrentVersion\ClosedCaptioning";

// Typing.
pub const AUTOCORRECT: Own = Own::new(TOUCH_KEYBOARD, "EnableAutocorrection", 1);
pub const SPELLING: Own = Own::new(TOUCH_KEYBOARD, "EnableSpellchecking", 1);
pub const TOUCH_SUGGEST: Own = Own::new(TOUCH_KEYBOARD, "EnableTextPrediction", 1);
pub const TOUCH_SPACE: Own = Own::new(TOUCH_KEYBOARD, "EnablePredictionSpaceInsertion", 1);
pub const TOUCH_PERIOD: Own = Own::new(TOUCH_KEYBOARD, "EnableDoubleTapSpace", 1);
pub const TOUCH_CAPITAL: Own = Own::new(TOUCH_KEYBOARD, "EnableAutoShiftEngage", 1);
pub const TOUCH_SOUND: Own = Own::new(TOUCH_KEYBOARD, "EnableKeyAudioFeedback", 1);
pub const TOUCH_BY_ITSELF: Own = Own::new(TOUCH_KEYBOARD, "EnableDesktopModeAutoInvoke", 0);
pub const SUGGEST: Own = Own::new(INPUT, "EnableHwkbTextPrediction", 0);
pub const KEYBOARD_CORRECT: Own = Own::new(INPUT, "EnableHwkbAutocorrection2", 0);
pub const MANY_LANGUAGES: Own = Own::new(INPUT, "MultilingualEnabled", 0);
pub const TYPING_COUNTS: Own = Own::new(INPUT, "InsightsEnabled", 1);

// The lock screen.
/// A picture of Microsoft's, another each day.
pub const LOCK_SPOTLIGHT: Own = Own::new(DELIVERY, "RotatingLockScreenEnabled", 0);
pub const LOCK_TIPS: Own = Own::new(DELIVERY, "RotatingLockScreenOverlayEnabled", 1);
pub const LOCK_TIPS_2: Own = Own::new(DELIVERY, "SubscribedContent-338387Enabled", 1);
const LOCK: &str = r"Software\Microsoft\Windows\CurrentVersion\Lock Screen";
pub const LOCK_WIDGETS: Own = Own::new(LOCK, "LockScreenWidgetsEnabled", 1);
pub const LOCK_SLIDES: Own = Own::new(LOCK, "SlideshowEnabled", 0);
pub const LOCK_NOTES: Own = Own::new(NOTIFY, "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK", 1);

// Displays and windows.
/// 1: windows of a display that goes stay where they were; otherwise they are minimized.
pub const DISPLAY_GONE: Own = Own::new(DESKTOP, "MonitorRemovalRecalcBehavior", 0);
/// 1: windows do not go back to a display that comes back.
pub const DISPLAY_BACK: Own = Own::new(DESKTOP, "RestorePreviousStateRecalcBehavior", 0);
/// The pointer gets past the corners of displays of different sizes.
pub const POINTER_EDGES: Own =
    Own::new(r"Control Panel\Cursors", "CursorDeadzoneJumpingSetting", 1);
pub const WHEEL_REVERSED: Own = Own::new(r"Control Panel\Mouse", "ReverseMouseWheelDirection", 0);
/// 0: scroll bars always show. Windows' apps from the Store read it.
pub const THIN_SCROLLBARS: Own = Own::new(r"Control Panel\Accessibility", "DynamicScrollbars", 1);
pub const TITLE_BARS: Own = Own::new(r"Software\Microsoft\Windows\DWM", "ColorPrevalence", 0);

// Signing in.
pub const RESTART_APPS: Own = Own::new(SIGN_IN, "RestartApps", 0);
pub const DYNAMIC_LOCK: Own = Own::new(SIGN_IN, "EnableGoodbye", 0);

// Between devices.
/// 0 nobody, 1 the user's own devices, 2 all.
pub const SHARE_APPS: Own = Own::new(DEVICES, "RomeSdkChannelUserAuthzPolicy", 1);
pub const NEARBY: Own = Own::new(DEVICES, "NearShareChannelUserAuthzPolicy", 0);
pub const DRAG_TRAY: Own = Own::new(DEVICES, "DragTrayEnabled", 1);
/// A notification when a Bluetooth device nearby is ready to pair (Swift Pair).
pub const QUICK_PAIR: Own = Own::new(
    r"Software\Microsoft\Windows\CurrentVersion\Bluetooth",
    "QuickPair",
    1,
);
pub const RESUME: Own = Own::new(
    r"Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume\Configuration",
    "IsResumeAllowed",
    1,
);

// Suggestions. <https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-experience>
pub const TAILORED: Own = Own::new(
    r"Software\Microsoft\Windows\CurrentVersion\Privacy",
    "TailoredExperiencesWithDiagnosticDataEnabled",
    1,
)
.strict();
pub const TYPING_HELP: Own = Own::new(r"Software\Microsoft\Input\TIPC", "Enabled", 0);
pub const TIPS: Own = Own::new(DELIVERY, "SubscribedContent-338389Enabled", 1);
pub const WELCOME: Own = Own::new(DELIVERY, "SubscribedContent-310093Enabled", 1);
pub const FINISH_SETUP: Own = Own::new(
    r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
    "ScoobeSystemSettingEnabled",
    1,
);
pub const SILENT_APPS: Own = Own::new(DELIVERY, "SilentInstalledAppsEnabled", 1);
pub const ACCOUNT_NOTES: Own = Own::new(
    r"Software\Microsoft\Windows\CurrentVersion\SystemSettings\AccountNotifications",
    "EnableAccountNotifications",
    1,
);

// Windows' own clipboard history, and what it sends to the user's other devices.
const CLIPBOARD: &str = r"Software\Microsoft\Clipboard";
pub const CLIPBOARD_HISTORY: Own = Own::new(CLIPBOARD, "EnableClipboardHistory", 0);
pub const CLIPBOARD_SENT: Own = Own::new(CLIPBOARD, "EnableCloudClipboard", 0);

// Narrator.
pub const NARRATOR_KEYS: Own = Own::new(NARRATOR_HERE, "WinEnterLaunchEnabled", 1);
/// 0 to 20.
pub const NARRATOR_SPEED: Own = Own::new(NARRATOR, "SpeechSpeed", 10);
pub const NARRATOR_PITCH: Own = Own::new(NARRATOR, "SpeechPitch", 10);
/// 1 to 5: how much it says.
pub const NARRATOR_SAYS: Own = Own::new(NARRATOR, "UserVerbosityLevel", 3);
pub const NARRATOR_LETTERS: Own = Own::new(NARRATOR_HERE, "EchoChars", 1);
pub const NARRATOR_WORDS: Own = Own::new(NARRATOR_HERE, "EchoWords", 1);
pub const NARRATOR_HINTS: Own = Own::new(NARRATOR_HERE, "ReadHints", 1);
pub const NARRATOR_QUIETER: Own = Own::new(NARRATOR_HERE, "DuckAudio", 1);
pub const NARRATOR_FRAME: Own = Own::new(NARRATOR, "NarratorCursorHighlight", 1);
pub const NARRATOR_MOUSE: Own = Own::new(NARRATOR_HERE, "CoupleNarratorCursorMouse", 0);

// Game recordings.
/// 0: 30 pictures a second, 1: 60.
pub const RECORD_FAST: Own = Own::new(RECORDING, "VideoEncodingFrameRateMode", 0);
pub const RECORD_POINTER: Own = Own::new(RECORDING, "CursorCaptureEnabled", 1);
pub const RECORD_SOUND: Own = Own::new(RECORDING, "AudioCaptureEnabled", 1);
pub const RECORD_VOICE: Own = Own::new(RECORDING, "MicrophoneCaptureEnabled", 0);

// USB. <https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/>
const USB: &str = r"Software\Microsoft\Shell\USB";
pub const USB_ERRORS: Own = Own::new(USB, "NotifyOnUsbErrors", 1);
pub const USB_CHARGER: Own = Own::new(USB, "NotifyOnWeakCharger", 1);

// Films in Windows' apps.
const VIDEO: &str = r"Software\Microsoft\Windows\CurrentVersion\VideoSettings";
pub const VIDEO_BETTER: Own = Own::new(VIDEO, "EnableAutoEnhanceDuringPlayback", 1);
pub const VIDEO_SMALL: Own = Own::new(VIDEO, "AllowLowResolution", 0);

// The file windows of other programs ("Open", "Save as").
/// 1 shows hidden files, 2 doesn't.
pub const HIDDEN_FILES: Own = Own::new(ADVANCED, "Hidden", 2);
pub const HIDE_ENDINGS: Own = Own::new(ADVANCED, "HideFileExt", 1);

// How captions in films look. The numbers are those of `Windows.Media.ClosedCaptioning`:
// <https://learn.microsoft.com/en-us/uwp/api/windows.media.closedcaptioning.closedcaptionproperties>
pub const CAPTION_COLOR: Own = Own::new(CAPTIONS, "CaptionColor", 0);
pub const CAPTION_CLEAR: Own = Own::new(CAPTIONS, "CaptionOpacity", 0);
pub const CAPTION_SIZE: Own = Own::new(CAPTIONS, "CaptionSize", 0);
pub const CAPTION_STYLE: Own = Own::new(CAPTIONS, "CaptionFontStyle", 0);
pub const CAPTION_EDGE: Own = Own::new(CAPTIONS, "CaptionEdgeEffect", 0);
pub const CAPTION_BACK: Own = Own::new(CAPTIONS, "BackgroundColor", 0);
pub const CAPTION_BACK_CLEAR: Own = Own::new(CAPTIONS, "BackgroundOpacity", 0);
pub const CAPTION_AREA: Own = Own::new(CAPTIONS, "RegionColor", 0);
pub const CAPTION_AREA_CLEAR: Own = Own::new(CAPTIONS, "RegionOpacity", 0);

/// Sets and says that windows take their title bars' color from the accent, or not.
pub fn set_title_bars(on: bool) -> crate::Result<()> {
    TITLE_BARS.set(on.into())?;
    crate::sysparam::broadcast(windows::core::w!("ImmersiveColorSet"));
    Ok(())
}

/// Num Lock is on when Windows starts.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-client/user-profiles-and-logon/num-lock-stays-disabled>
const START_LIGHTS: Own =
    Own::new(r"Control Panel\Keyboard", "InitialKeyboardIndicators", 0).text();
const NUM_LOCK: u32 = 2;

pub fn num_lock_at_start() -> bool {
    START_LIGHTS.get() & NUM_LOCK != 0
}

pub fn set_num_lock_at_start(on: bool) -> crate::Result<()> {
    let now = START_LIGHTS.get();
    START_LIGHTS.set(if on { now | NUM_LOCK } else { now & !NUM_LOCK })
}

// --- The keys that change the keyboard's language --------------------------------------------

/// The keys held together to change the keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChangeKeys {
    AltShift,
    CtrlShift,
    /// The key left of 1.
    Grave,
    None,
}

const TOGGLE: &str = r"Keyboard Layout\Toggle";

impl ChangeKeys {
    pub const ALL: [(ChangeKeys, &'static str); 4] = [
        (ChangeKeys::AltShift, "Alt+Shift"),
        (ChangeKeys::CtrlShift, "Ctrl+Shift"),
        (ChangeKeys::Grave, "The key left of 1"),
        (ChangeKeys::None, "None"),
    ];

    /// (Pure; unit tested.)
    fn from_number(n: &str) -> Self {
        match n.trim() {
            "2" => ChangeKeys::CtrlShift,
            "3" => ChangeKeys::None,
            "4" => ChangeKeys::Grave,
            _ => ChangeKeys::AltShift,
        }
    }

    fn number(self) -> &'static str {
        match self {
            ChangeKeys::AltShift => "1",
            ChangeKeys::CtrlShift => "2",
            ChangeKeys::None => "3",
            ChangeKeys::Grave => "4",
        }
    }

    pub fn now() -> Self {
        let n = reg_string(HKEY_CURRENT_USER, TOGGLE, "Language Hotkey");
        Self::from_number(&n.unwrap_or_default())
    }

    /// Windows reads it again at once (`SPI_SETLANGTOGGLE`).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
    pub fn set(self) -> crate::Result<()> {
        // The other pair changes between keyboards of one language; never the same keys.
        let layout = match self {
            ChangeKeys::AltShift => "2",
            ChangeKeys::CtrlShift => "1",
            ChangeKeys::Grave | ChangeKeys::None => "3",
        };
        userreg::set_text(TOGGLE, "Language Hotkey", self.number())?;
        userreg::set_text(TOGGLE, "Hotkey", self.number())?;
        userreg::set_text(TOGGLE, "Layout Hotkey", layout)?;
        // SAFETY: the action takes no pointer.
        unsafe {
            crate::sysparam::set(
                windows::Win32::UI::WindowsAndMessaging::SPI_SETLANGTOGGLE,
                0,
                None,
            )
        }
    }
}

// --- What every window has a keyboard of its own ---------------------------------------------

/// Whether every window remembers its own keyboard; `None` when Windows doesn't say.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
pub fn keyboard_per_window() -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETTHREADLOCALINPUTSETTINGS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut on = windows::core::BOOL(0);
    // SAFETY: the action writes one BOOL, which is a local's.
    unsafe {
        SystemParametersInfoW(
            SPI_GETTHREADLOCALINPUTSETTINGS,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    Some(on.as_bool())
}

pub fn set_keyboard_per_window(on: bool) -> crate::Result<()> {
    // SAFETY: the action takes its value in place of a pointer, as documented.
    unsafe {
        crate::sysparam::save(
            windows::Win32::UI::WindowsAndMessaging::SPI_SETTHREADLOCALINPUTSETTINGS,
            0,
            Some(usize::from(on) as *mut core::ffi::c_void),
        )
    }
}

// --- Icons of Windows' on the desktop ---------------------------------------------------------

/// An icon of Windows' own that the desktop can show.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DesktopIcon {
    ThisPc,
    Files,
    Network,
    RecycleBin,
    ControlPanel,
}

impl DesktopIcon {
    pub const ALL: [(DesktopIcon, &'static str); 5] = [
        (DesktopIcon::ThisPc, "This PC"),
        (DesktopIcon::Files, "Your files"),
        (DesktopIcon::Network, "Network"),
        (DesktopIcon::RecycleBin, "Recycle Bin"),
        (DesktopIcon::ControlPanel, "Control Panel"),
    ];

    /// The shell's class of it.
    /// <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid>
    pub fn class(self) -> &'static str {
        match self {
            DesktopIcon::ThisPc => "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            DesktopIcon::Files => "{59031A47-3F72-44A7-89C5-5595FE6B30EE}",
            DesktopIcon::Network => "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}",
            DesktopIcon::RecycleBin => "{645FF040-5081-101B-9F08-00AA002F954E}",
            DesktopIcon::ControlPanel => "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}",
        }
    }

    fn own(self) -> Own {
        const KEY: &str =
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel";
        let hidden = self != DesktopIcon::RecycleBin;
        Own::new(KEY, self.class(), hidden.into())
    }

    pub fn shown(self) -> bool {
        !self.own().on()
    }

    /// Explorer looks when it is told that icons changed; so does CrowShell's desktop.
    pub fn show(self, yes: bool) -> crate::Result<()> {
        self.own().set(u32::from(!yes))?;
        use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_FLUSHNOWAIT, SHChangeNotify};
        // SAFETY: the event takes no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSHNOWAIT, None, None) };
        Ok(())
    }

    /// The names the shell knows the shown ones by ("::{...}").
    pub fn all_shown() -> Vec<String> {
        Self::ALL
            .iter()
            .filter(|(i, _)| i.shown())
            .map(|(i, _)| format!("::{}", i.class()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_by_number() {
        for (k, _) in ChangeKeys::ALL {
            assert_eq!(ChangeKeys::from_number(k.number()), k);
        }
        assert_eq!(ChangeKeys::from_number(""), ChangeKeys::AltShift);
    }

    #[test]
    fn reads_this_user() {
        // Reading never fails, whatever was set.
        let _ = (SPELLING.on(), NARRATOR_SPEED.get(), num_lock_at_start());
        let _ = (ChangeKeys::now(), keyboard_per_window());
        assert!(DesktopIcon::all_shown().len() <= DesktopIcon::ALL.len());
    }
}
