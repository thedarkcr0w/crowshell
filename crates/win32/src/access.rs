//! Accessibility preferences of the current user: Sticky Keys, Filter Keys, Toggle Keys and
//! Mouse Keys with all their options, contrast themes, the text cursor, the focus border,
//! visual signs for sounds, animation effects, always-underlined access keys, how long
//! notifications stay, which helpers start at sign-in, and the size of the text of title
//! bars, menus, message boxes, palette titles, icons and tooltips (Windows 7's "Advanced
//! appearance", Windows 10's "Change only the text size"). Read and written with
//! `SystemParametersInfoW`, saved to the profile, as Windows' Settings does; windows are told
//! without waiting for them (`sysparam`).
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-stickykeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-filterkeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-togglekeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mousekeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-highcontrastw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-soundsentryw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-audiodescription>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcaretblinktime>
//! - <https://learn.microsoft.com/en-us/windows/win32/winauto/ease-of-access---assistive-technology-registration>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-nonclientmetricsw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dimm/ns-dimm-logfontw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdpiforsystem>

use windows::Win32::Graphics::Gdi::LOGFONTW;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Accessibility::{
    FILTERKEYS, HCF_HIGHCONTRASTON, HIGHCONTRASTW, MOUSEKEYS, SOUNDSENTRYW, SSF_SOUNDSENTRYON,
    SSWF_DISPLAY, SSWF_NONE, SSWF_TITLE, SSWF_WINDOW, STICKYKEYS, STICKYKEYS_FLAGS, TOGGLEKEYS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AUDIODESCRIPTION, GetCaretBlinkTime, NONCLIENTMETRICSW, SPI_GETACTIVEWINDOWTRACKING,
    SPI_GETAUDIODESCRIPTION, SPI_GETCARETWIDTH, SPI_GETCLIENTAREAANIMATION,
    SPI_GETDISABLEOVERLAPPEDCONTENT, SPI_GETFILTERKEYS, SPI_GETFOCUSBORDERWIDTH,
    SPI_GETHIGHCONTRAST, SPI_GETICONTITLELOGFONT, SPI_GETKEYBOARDCUES, SPI_GETMESSAGEDURATION,
    SPI_GETMOUSEKEYS, SPI_GETNONCLIENTMETRICS, SPI_GETSHOWSOUNDS, SPI_GETSOUNDSENTRY,
    SPI_GETSTICKYKEYS, SPI_GETTOGGLEKEYS, SPI_SETACTIVEWINDOWTRACKING, SPI_SETAUDIODESCRIPTION,
    SPI_SETCARETWIDTH, SPI_SETCLIENTAREAANIMATION, SPI_SETDISABLEOVERLAPPEDCONTENT,
    SPI_SETFILTERKEYS, SPI_SETFOCUSBORDERHEIGHT, SPI_SETFOCUSBORDERWIDTH, SPI_SETHIGHCONTRAST,
    SPI_SETICONTITLELOGFONT, SPI_SETKEYBOARDCUES, SPI_SETMESSAGEDURATION, SPI_SETMOUSEKEYS,
    SPI_SETNONCLIENTMETRICS, SPI_SETSHOWSOUNDS, SPI_SETSOUNDSENTRY, SPI_SETSTICKYKEYS,
    SPI_SETTOGGLEKEYS, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCaretBlinkTime, SystemParametersInfoW,
};
use windows::core::PWSTR;

const NONE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

/// A structure `SystemParametersInfoW` reads and writes whole.
///
/// # Safety
/// `GET` and `SET` must document a pointer to `Self` in pvParam and its size in uiParam, and
/// `empty` must set the size in it.
unsafe trait Params: Sized {
    const GET: SYSTEM_PARAMETERS_INFO_ACTION;
    const SET: SYSTEM_PARAMETERS_INFO_ACTION;
    fn empty() -> Self;
}

macro_rules! params {
    ($t:ident, $get:ident, $set:ident) => {
        // SAFETY: as documented for both actions (the pages above).
        unsafe impl Params for $t {
            const GET: SYSTEM_PARAMETERS_INFO_ACTION = $get;
            const SET: SYSTEM_PARAMETERS_INFO_ACTION = $set;
            fn empty() -> Self {
                Self {
                    cbSize: size_of::<Self>() as u32,
                    ..Default::default()
                }
            }
        }
    };
}

params!(STICKYKEYS, SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS);
params!(FILTERKEYS, SPI_GETFILTERKEYS, SPI_SETFILTERKEYS);
params!(TOGGLEKEYS, SPI_GETTOGGLEKEYS, SPI_SETTOGGLEKEYS);
params!(MOUSEKEYS, SPI_GETMOUSEKEYS, SPI_SETMOUSEKEYS);
params!(HIGHCONTRASTW, SPI_GETHIGHCONTRAST, SPI_SETHIGHCONTRAST);
params!(SOUNDSENTRYW, SPI_GETSOUNDSENTRY, SPI_SETSOUNDSENTRY);
params!(
    AUDIODESCRIPTION,
    SPI_GETAUDIODESCRIPTION,
    SPI_SETAUDIODESCRIPTION
);

fn get<T: Params>() -> crate::Result<T> {
    let mut t = T::empty();
    // SAFETY: per the trait's contract; `t` outlives the call.
    unsafe {
        SystemParametersInfoW(
            T::GET,
            size_of::<T>() as u32,
            Some((&mut t as *mut T).cast()),
            NONE,
        )
    }?;
    Ok(t)
}

fn put<T: Params>(mut t: T) -> crate::Result<()> {
    // SAFETY: per the trait's contract; `t` outlives the call.
    unsafe {
        crate::sysparam::save(
            T::SET,
            size_of::<T>() as u32,
            Some((&mut t as *mut T).cast()),
        )
    }
}

// --- The keyboard's helpers -----------------------------------------------------------------

/// One of the keyboard helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keys {
    Sticky,
    Filter,
    Toggle,
    /// The pointer is moved with the number pad.
    Mouse,
}

/// What can be switched about a keyboard helper: the bits of its `dwFlags` (WinUser.h has
/// the same values under four names, `SKF_`, `FKF_`, `TKF_` and `MKF_`).
pub mod bit {
    /// The feature is on.
    pub const ON: u32 = 0x1;
    /// Its keyboard shortcut works.
    pub const SHORTCUT: u32 = 0x4;
    /// The shortcut asks before it turns the feature on.
    pub const ASK: u32 = 0x8;
    /// A sound when the shortcut turns it on or off.
    pub const SOUND: u32 = 0x10;
    /// Sticky keys: a sound for each modifier key. Filter keys: a click for each key.
    pub const CLICK: u32 = 0x40;
    /// Mouse keys: Ctrl speeds the pointer up, Shift slows it down.
    pub const MODIFIERS: u32 = 0x40;
    /// Sticky keys: pressing one twice locks it.
    pub const LOCK: u32 = 0x80;
    /// Mouse keys: the number pad moves the pointer while Num Lock is on (else while off).
    pub const NUM_LOCK: u32 = 0x80;
    /// Sticky keys: pressing one together with another key turns the feature off.
    pub const TWO_KEYS_OFF: u32 = 0x100;
}

/// A helper's flags ([`bit`]), or `None` when Windows did not answer.
pub fn flags(k: Keys) -> Option<u32> {
    match k {
        Keys::Sticky => get::<STICKYKEYS>().map(|s| s.dwFlags.0),
        Keys::Filter => get::<FILTERKEYS>().map(|s| s.dwFlags),
        Keys::Toggle => get::<TOGGLEKEYS>().map(|s| s.dwFlags),
        Keys::Mouse => get::<MOUSEKEYS>().map(|s| s.dwFlags),
    }
    .ok()
}

/// Switches one of a helper's [`bit`]s; the others are kept.
pub fn set_flag(k: Keys, bit: u32, on: bool) -> crate::Result<()> {
    let set = |f: u32| if on { f | bit } else { f & !bit };
    match k {
        Keys::Sticky => {
            let mut s: STICKYKEYS = get()?;
            s.dwFlags = STICKYKEYS_FLAGS(set(s.dwFlags.0));
            put(s)
        }
        Keys::Filter => {
            let mut s: FILTERKEYS = get()?;
            s.dwFlags = set(s.dwFlags);
            put(s)
        }
        Keys::Toggle => {
            let mut s: TOGGLEKEYS = get()?;
            s.dwFlags = set(s.dwFlags);
            put(s)
        }
        Keys::Mouse => {
            let mut s: MOUSEKEYS = get()?;
            s.dwFlags = set(s.dwFlags);
            put(s)
        }
    }
}

/// What Filter Keys do with a key, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// How long a key is held until it counts (slow keys).
    pub wait: u32,
    /// How long until a held key repeats, and between the repeats; 0: it doesn't.
    pub delay: u32,
    pub repeat: u32,
    /// The same key again sooner than this is ignored (bounce keys). Not together with
    /// `wait`: one of them is 0.
    pub bounce: u32,
}

pub fn filter() -> Option<Filter> {
    get::<FILTERKEYS>().ok().map(|s| Filter {
        wait: s.iWaitMSec,
        delay: s.iDelayMSec,
        repeat: s.iRepeatMSec,
        bounce: s.iBounceMSec,
    })
}

/// Either slow keys or bounce keys: the documentation allows one of them to be more than 0.
pub fn set_filter(f: Filter) -> crate::Result<()> {
    let mut s: FILTERKEYS = get()?;
    s.iWaitMSec = f.wait.min(20_000);
    s.iDelayMSec = f.delay.min(20_000);
    s.iRepeatMSec = f.repeat.min(20_000);
    s.iBounceMSec = if f.wait > 0 { 0 } else { f.bounce.min(20_000) };
    put(s)
}

/// How Mouse Keys move the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseSpeed {
    /// Pixels a second, at most (10 to 360).
    pub top: u32,
    /// Milliseconds until it gets there (1000 to 5000).
    pub rise: u32,
}

pub fn mouse_speed() -> Option<MouseSpeed> {
    get::<MOUSEKEYS>().ok().map(|s| MouseSpeed {
        top: s.iMaxSpeed,
        rise: s.iTimeToMaxSpeed,
    })
}

pub fn set_mouse_speed(m: MouseSpeed) -> crate::Result<()> {
    let mut s: MOUSEKEYS = get()?;
    s.iMaxSpeed = m.top.clamp(10, 360);
    s.iTimeToMaxSpeed = m.rise.clamp(1000, 5000);
    put(s)
}

// --- Contrast themes ------------------------------------------------------------------------

/// The contrast themes of Windows 11 as Settings calls them, and the names of their color
/// schemes.
pub const CONTRAST: [(&str, &str); 4] = [
    ("Aquatic", "High Contrast Black"),
    ("Desert", "High Contrast White"),
    ("Dusk", "High Contrast #1"),
    ("Night sky", "High Contrast #2"),
];

/// Whether a contrast theme is on, and the one that is (or would be): an index of
/// [`CONTRAST`], `None` for one of the user's own.
pub fn contrast() -> Option<(bool, Option<usize>)> {
    let h: HIGHCONTRASTW = get().ok()?;
    let on = h.dwFlags.contains(HCF_HIGHCONTRASTON);
    let name = if h.lpszDefaultScheme.is_null() {
        String::new()
    } else {
        // SAFETY: Windows points it at the scheme's name, NUL-terminated, in memory of its
        // own that lives on after the call.
        unsafe { h.lpszDefaultScheme.to_string() }.unwrap_or_default()
    };
    let i = CONTRAST
        .iter()
        .position(|(_, scheme)| scheme.eq_ignore_ascii_case(&name));
    Some((on, i))
}

/// Turns a contrast theme ([`CONTRAST`]) on, or them all off. Takes Windows a few seconds:
/// worker threads only.
pub fn set_contrast(theme: Option<usize>) -> crate::Result<()> {
    let mut h: HIGHCONTRASTW = get()?;
    let mut name = Vec::new();
    match theme.and_then(|i| CONTRAST.get(i)) {
        Some((_, scheme)) => {
            name = crate::wide(scheme);
            h.dwFlags.0 |= HCF_HIGHCONTRASTON.0;
            h.lpszDefaultScheme = PWSTR(name.as_mut_ptr());
        }
        None => h.dwFlags.0 &= !HCF_HIGHCONTRASTON.0,
    }
    let r = put(h);
    drop(name); // it was read by the call
    r
}

// --- Signs for sounds -----------------------------------------------------------------------

/// What flashes when Windows plays a warning sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flash {
    Nothing,
    TitleBar,
    Window,
    Screen,
}

pub fn flash() -> Option<Flash> {
    let s: SOUNDSENTRYW = get().ok()?;
    Some(match s.iWindowsEffect {
        _ if !s.dwFlags.contains(SSF_SOUNDSENTRYON) => Flash::Nothing,
        SSWF_TITLE => Flash::TitleBar,
        SSWF_WINDOW => Flash::Window,
        SSWF_DISPLAY => Flash::Screen,
        _ => Flash::Nothing,
    })
}

pub fn set_flash(f: Flash) -> crate::Result<()> {
    let mut s: SOUNDSENTRYW = get()?;
    s.iWindowsEffect = match f {
        Flash::Nothing => SSWF_NONE,
        Flash::TitleBar => SSWF_TITLE,
        Flash::Window => SSWF_WINDOW,
        Flash::Screen => SSWF_DISPLAY,
    };
    match f {
        Flash::Nothing => s.dwFlags.0 &= !SSF_SOUNDSENTRYON.0,
        _ => s.dwFlags.0 |= SSF_SOUNDSENTRYON.0,
    }
    put(s)
}

/// Films say what can be seen, where they have a track for it.
pub fn set_audio_description(on: bool) -> crate::Result<()> {
    let mut a: AUDIODESCRIPTION = get()?;
    a.Enabled = on.into();
    put(a)
}

// --- Single values --------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub animations: Option<bool>,
    pub underline_keys: Option<bool>,
    /// Seconds notifications stay on screen.
    pub message_seconds: Option<u32>,
    /// Pixels.
    pub caret_width: Option<u32>,
    pub focus_width: Option<u32>,
    /// Apps show in writing what they say with a sound only.
    pub show_sounds: Option<bool>,
    pub audio_description: Option<bool>,
    /// Pictures behind text in windows.
    pub backgrounds: Option<bool>,
    /// The window under the pointer is the one typed in.
    pub hover_activates: Option<bool>,
}

fn get_u32(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    // SAFETY: the actions passed here write one 32-bit value (BOOL or ULONG) through pvParam.
    unsafe { SystemParametersInfoW(action, 0, Some((&mut v as *mut u32).cast()), NONE) }
        .ok()
        .map(|()| v)
}

pub fn read() -> Prefs {
    let on = |a| get_u32(a).map(|v| v != 0);
    Prefs {
        animations: on(SPI_GETCLIENTAREAANIMATION),
        underline_keys: on(SPI_GETKEYBOARDCUES),
        message_seconds: get_u32(SPI_GETMESSAGEDURATION),
        caret_width: get_u32(SPI_GETCARETWIDTH),
        focus_width: get_u32(SPI_GETFOCUSBORDERWIDTH),
        show_sounds: on(SPI_GETSHOWSOUNDS),
        audio_description: get::<AUDIODESCRIPTION>().ok().map(|a| a.Enabled.as_bool()),
        backgrounds: on(SPI_GETDISABLEOVERLAPPEDCONTENT).map(|off| !off),
        hover_activates: on(SPI_GETACTIVEWINDOWTRACKING),
    }
}

/// A "set" action whose new value goes in pvParam itself (the documentation: "The pvParam
/// parameter is a BOOL variable" / "specifies the message duration").
fn set_value(action: SYSTEM_PARAMETERS_INFO_ACTION, v: u32) -> crate::Result<()> {
    // SAFETY: the value travels in the pointer; nothing is dereferenced.
    unsafe { crate::sysparam::save(action, 0, Some(v as usize as *mut core::ffi::c_void)) }
}

/// Whether the user wants animation effects (Settings > Accessibility > Visual effects);
/// true when it cannot be read, as Windows' default.
pub fn animations() -> bool {
    get_u32(SPI_GETCLIENTAREAANIMATION).is_none_or(|v| v != 0)
}

/// Animation effects in Windows (windows opening and closing, controls fading).
pub fn set_animations(on: bool) -> crate::Result<()> {
    set_value(SPI_SETCLIENTAREAANIMATION, on as u32)
}

/// Always underline menu access keys.
pub fn set_underline_keys(on: bool) -> crate::Result<()> {
    set_value(SPI_SETKEYBOARDCUES, on as u32)
}

/// Seconds notifications stay on screen (5 to 300, as Windows Settings offers).
pub fn set_message_seconds(s: u32) -> crate::Result<()> {
    set_value(SPI_SETMESSAGEDURATION, s.clamp(5, 300))
}

/// How thick the text cursor is, in pixels (1 to 20).
pub fn set_caret_width(px: u32) -> crate::Result<()> {
    set_value(SPI_SETCARETWIDTH, px.clamp(1, 20))
}

/// How thick the border around what has the keyboard is, in pixels (1 to 20).
pub fn set_focus_width(px: u32) -> crate::Result<()> {
    set_value(SPI_SETFOCUSBORDERHEIGHT, px.clamp(1, 20))?;
    set_value(SPI_SETFOCUSBORDERWIDTH, px.clamp(1, 20))
}

pub fn set_show_sounds(on: bool) -> crate::Result<()> {
    // SAFETY: the value is uiParam; there is no pointer.
    unsafe { crate::sysparam::save(SPI_SETSHOWSOUNDS, on as u32, None) }
}

pub fn set_backgrounds(on: bool) -> crate::Result<()> {
    set_value(SPI_SETDISABLEOVERLAPPEDCONTENT, !on as u32)
}

pub fn set_hover_activates(on: bool) -> crate::Result<()> {
    set_value(SPI_SETACTIVEWINDOWTRACKING, on as u32)
}

/// How long the text cursor shows and hides, in milliseconds; `None`: it does not blink.
pub fn caret_blink() -> Option<u32> {
    // SAFETY: a plain query.
    let ms = unsafe { GetCaretBlinkTime() };
    (ms != u32::MAX && ms != 0).then_some(ms)
}

/// For this session, and (Control Panel's value) for the ones after it.
pub fn set_caret_blink(ms: Option<u32>) -> crate::Result<()> {
    let ms = ms.map(|m| m.clamp(200, 1200));
    // SAFETY: a plain value; INFINITE means it does not blink.
    unsafe { SetCaretBlinkTime(ms.unwrap_or(u32::MAX)) }?;
    let text = ms.map_or("-1".to_string(), |m| m.to_string());
    crate::userreg::set_text(r"Control Panel\Desktop", "CursorBlinkRate", &text)
}

const ACCESSIBILITY: &str = r"Software\Microsoft\Accessibility";

/// How large text is, in percent: 100 to 225. Windows' Settings keep it in this value, and
/// apps read it as `UISettings.TextScaleFactor`.
/// <https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.textscalefactor>
pub fn text_scale() -> u32 {
    crate::sysinfo::reg_dword(HKEY_CURRENT_USER, ACCESSIBILITY, "TextScaleFactor").unwrap_or(100)
}

/// Apps follow it when they start.
pub fn set_text_scale(percent: u32) -> crate::Result<()> {
    crate::userreg::set_dword(ACCESSIBILITY, "TextScaleFactor", percent.clamp(100, 225))
}

// --- What starts at sign-in -----------------------------------------------------------------

/// The Ease of Access list of what starts at sign-in, for this user: names separated by
/// commas ("Running at installation and on the logon desktop" in the registration page).
const EASE: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Accessibility";
const LIST: &str = "Configuration";

fn listed(list: &str, name: &str) -> bool {
    list.split(',').any(|n| n.trim().eq_ignore_ascii_case(name))
}

fn with(list: &str, name: &str, on: bool) -> String {
    let mut v: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(name))
        .collect();
    if on {
        v.push(name);
    }
    v.join(",")
}

fn ease_list() -> String {
    crate::sysinfo::reg_string(HKEY_CURRENT_USER, EASE, LIST).unwrap_or_default()
}

/// Whether a helper of Windows' (its name in Ease of Access, such as "Narrator") starts when
/// this user signs in.
pub fn starts_at_sign_in(name: &str) -> bool {
    listed(&ease_list(), name)
}

pub fn set_starts_at_sign_in(name: &str, on: bool) -> crate::Result<()> {
    crate::userreg::set_text(EASE, LIST, &with(&ease_list(), name, on))
}

// --- The text of window parts ---------------------------------------------------------------

/// A part of windows whose text has a size of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    TitleBars,
    Menus,
    MessageBoxes,
    /// The small title bars of tool windows.
    PaletteTitles,
    /// The names under icons.
    Icons,
    /// And status bars.
    Tooltips,
}

impl Part {
    pub const ALL: [Part; 6] = [
        Part::TitleBars,
        Part::Menus,
        Part::MessageBoxes,
        Part::PaletteTitles,
        Part::Icons,
        Part::Tooltips,
    ];
}

/// The smallest and largest size, in points, as Windows 10 offered them.
pub const POINTS: (u32, u32) = (6, 24);
/// Windows' own size, in points (Segoe UI 9).
pub const USUAL_POINTS: u32 = 9;

/// A part's text: its size in points, and whether it is bold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PartText {
    pub points: u32,
    pub bold: bool,
}

/// The height of a font (`lfHeight`, negative: the characters' own) in points, where the
/// heights are counted at `dpi`. (Pure; unit tested.)
pub fn points_of(height: i32, dpi: u32) -> u32 {
    let px = height.unsigned_abs() as u64;
    (px * 72 + u64::from(dpi.max(1)) / 2) as u32 / dpi.max(1)
}

/// The height (`lfHeight`) of a font of `points` at `dpi`. (Pure; unit tested.)
pub fn height_of(points: u32, dpi: u32) -> i32 {
    -(((u64::from(points) * u64::from(dpi) + 36) / 72) as i32)
}

/// `weight` as bold or not, and back. (Pure; unit tested.)
fn is_bold(weight: i32) -> bool {
    weight >= 600
}

fn weight(bold: bool) -> i32 {
    if bold { 700 } else { 400 }
}

/// The heights `SystemParametersInfoW` reads and writes are counted at the system's DPI, as
/// the calling thread sees it (96 for a program that isn't aware of DPI).
fn units() -> u32 {
    crate::dpi::system_dpi()
}

fn metrics() -> crate::Result<NONCLIENTMETRICSW> {
    let mut m = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure with its size set, as SPI_GETNONCLIENTMETRICS documents.
    unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            m.cbSize,
            Some((&mut m as *mut NONCLIENTMETRICSW).cast()),
            NONE,
        )
    }?;
    Ok(m)
}

fn icon_font() -> crate::Result<LOGFONTW> {
    let mut f = LOGFONTW::default();
    // SAFETY: a LOGFONTW and its size, as SPI_GETICONTITLELOGFONT documents.
    unsafe {
        SystemParametersInfoW(
            SPI_GETICONTITLELOGFONT,
            size_of::<LOGFONTW>() as u32,
            Some((&mut f as *mut LOGFONTW).cast()),
            NONE,
        )
    }?;
    Ok(f)
}

fn font_of(m: &mut NONCLIENTMETRICSW, p: Part) -> Option<&mut LOGFONTW> {
    Some(match p {
        Part::TitleBars => &mut m.lfCaptionFont,
        Part::Menus => &mut m.lfMenuFont,
        Part::MessageBoxes => &mut m.lfMessageFont,
        Part::PaletteTitles => &mut m.lfSmCaptionFont,
        Part::Tooltips => &mut m.lfStatusFont,
        Part::Icons => return None,
    })
}

/// How large a part's text is; `None` when Windows doesn't say.
pub fn part_text(p: Part) -> Option<PartText> {
    let f = match p {
        Part::Icons => icon_font().ok()?,
        _ => *font_of(&mut metrics().ok()?, p)?,
    };
    Some(PartText {
        points: points_of(f.lfHeight, units()),
        bold: is_bold(f.lfWeight),
    })
}

/// Changes the size of a part's text (within [`POINTS`]) for this session and the ones after
/// it; the other parts and their fonts stay as they are. Windows' windows follow at once,
/// other programs' when they read it again.
pub fn set_part_text(p: Part, t: PartText) -> crate::Result<()> {
    let points = t.points.clamp(POINTS.0, POINTS.1);
    let height = height_of(points, units());
    if p == Part::Icons {
        let mut f = icon_font()?;
        f.lfHeight = height;
        f.lfWidth = 0;
        f.lfWeight = weight(t.bold);
        // SAFETY: the LOGFONTW read above and its size, as SPI_SETICONTITLELOGFONT documents.
        return unsafe {
            crate::sysparam::save(
                SPI_SETICONTITLELOGFONT,
                size_of::<LOGFONTW>() as u32,
                Some((&mut f as *mut LOGFONTW).cast()),
            )
        };
    }
    let mut m = metrics()?;
    if let Some(f) = font_of(&mut m, p) {
        f.lfHeight = height;
        f.lfWidth = 0;
        f.lfWeight = weight(t.bold);
    }
    // SAFETY: the structure read above, with its size, as SPI_SETNONCLIENTMETRICS documents.
    unsafe {
        crate::sysparam::save(
            SPI_SETNONCLIENTMETRICS,
            m.cbSize,
            Some((&mut m as *mut NONCLIENTMETRICSW).cast()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_of_text_in_points() {
        // Segoe UI 9, as Windows has it, at 100 % and 150 %.
        assert_eq!(points_of(-12, 96), 9);
        assert_eq!(points_of(-18, 144), 9);
        assert_eq!(height_of(9, 96), -12);
        assert_eq!(height_of(9, 144), -18);
        assert_eq!(height_of(11, 120), -18);
        for dpi in [96, 120, 144, 168, 192] {
            for pt in POINTS.0..=POINTS.1 {
                assert_eq!(points_of(height_of(pt, dpi), dpi), pt, "{pt} at {dpi}");
            }
        }
        // Positive heights (the cell's) are read as they are; nothing divides by zero.
        assert_eq!(points_of(16, 96), 12);
        assert_eq!(points_of(-12, 0), 864);
        assert!(is_bold(weight(true)) && !is_bold(weight(false)) && !is_bold(0));
    }

    /// What a program aware of each display's DPI reads is counted at the system's DPI: the
    /// same as `SystemParametersInfoForDpi` says for it. Reads only.
    #[test]
    #[ignore]
    fn reads_text_of_window_parts() {
        let _ = crate::dpi::enable_per_monitor_v2();
        let dpi = units();
        let mut m = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: as in `metrics`.
        unsafe {
            windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                m.cbSize,
                Some((&mut m as *mut NONCLIENTMETRICSW).cast()),
                0,
                dpi,
            )
        }
        .unwrap();
        let here = metrics().unwrap();
        println!(
            "dpi {dpi}: {} and {}",
            here.lfCaptionFont.lfHeight, m.lfCaptionFont.lfHeight
        );
        assert_eq!(here.lfCaptionFont.lfHeight, m.lfCaptionFont.lfHeight);
        assert_eq!(here.lfMenuFont.lfHeight, m.lfMenuFont.lfHeight);
        for p in Part::ALL {
            println!("{p:?}: {:?}", part_text(p));
        }
    }

    #[test]
    fn ease_of_access_list() {
        assert!(!listed("", "Narrator"));
        assert!(listed("osk, narrator", "Narrator"));
        assert_eq!(with("", "Narrator", true), "Narrator");
        assert_eq!(with("osk,narrator", "Narrator", true), "osk,Narrator");
        assert_eq!(with("osk,narrator,", "Narrator", false), "osk");
        assert_eq!(with("narrator", "Narrator", false), "");
    }

    /// Reads this user's accessibility preferences (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_preferences() {
        println!("{:?}", read());
        for k in [Keys::Sticky, Keys::Filter, Keys::Toggle, Keys::Mouse] {
            println!("{k:?} {:?}", flags(k).map(|f| format!("{f:#x}")));
        }
        println!("{:?} {:?} {:?}", filter(), mouse_speed(), contrast());
        println!("{:?} {:?} {}", flash(), caret_blink(), text_scale());
        assert!(flags(Keys::Sticky).is_some() && contrast().is_some());
    }
}
