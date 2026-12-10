//! What Windows' pages about games and graphics set: which graphics card an app gets, Game
//! Mode, recording in the background, and how games that run in a window are shown.
//!
//! What is documented (how it works, and that Windows' page is where it is chosen):
//!
//! - hardware-accelerated scheduling, as the driver tells:
//!   <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_wddm_2_7_caps>
//! - which card is the saving and which the fast one:
//!   <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_6/nf-dxgi1_6-idxgifactory6-enumadapterbygpupreference>
//! - Game Mode: <https://learn.microsoft.com/en-us/uwp/api/windows.gaming.preview.gamesenumeration.gamemodeconfiguration>
//!
//! The registry values themselves are not: they are the ones Windows' own pages write, and
//! nothing but those pages reads or explains them. Settings says so.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter,
    D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_WDDM_2_7_CAPS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_DWORD, RegSetKeyValueW};
use windows::core::w;

use crate::registry::{self, Key, Kind, Root, Value};

const GPU: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";
const GLOBAL: &str = "DirectXUserGlobalSettings";
pub(crate) const LAYERS: &str =
    r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
const NO_FULLSCREEN: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";
const GAME_BAR: &str = r"Software\Microsoft\GameBar";
const DVR: &str = r"Software\Microsoft\Windows\CurrentVersion\GameDVR";
const STORE: &str = r"System\GameConfigStore";

pub(crate) fn key(path: &str) -> Key {
    Key::new(Root::CurrentUser, path)
}

pub(crate) fn text(path: &str, name: &str) -> String {
    registry::value(&key(path), name)
        .ok()
        .flatten()
        .filter(|v| matches!(v.kind, Kind::Text | Kind::Expand))
        .map(|v| v.text())
        .unwrap_or_default()
}

fn make(path: &str) -> crate::Result<()> {
    let k = key(path);
    if registry::keys(&k).is_ok() {
        return Ok(());
    }
    if let Some(up) = k.parent().filter(|p| !p.path.is_empty()) {
        make(&up.path)?;
    }
    registry::create_key(&k)
}

/// Writes a text; an empty one goes.
pub(crate) fn set_text(path: &str, name: &str, text: &str) -> crate::Result<()> {
    if text.is_empty() {
        return match registry::value(&key(path), name) {
            Ok(Some(_)) => registry::delete_value(&key(path), name),
            _ => Ok(()),
        };
    }
    make(path)?;
    let v = Value::parse(name, Kind::Text, text).map_err(|_| crate::Error::empty())?;
    registry::set(&key(path), &v)
}

fn flag(path: &str, name: &str) -> Option<bool> {
    let v = registry::value(&key(path), name).ok().flatten()?;
    Some(v.number()? != 0)
}

fn set_flag(path: &str, name: &str, on: bool) -> crate::Result<()> {
    crate::userreg::set_dword(path, name, on as u32)
}

// --- "Name=1;Other=2;" ----------------------------------------------------------------------

/// The number `name` has in a list such as "GpuPreference=2;AutoHDREnable=1;".
fn part(list: &str, name: &str) -> Option<u32> {
    list.split(';')
        .filter_map(|p| p.split_once('='))
        .find(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.trim().parse().ok())
}

/// The list with `name` as `v`, or without it; everything else stays.
fn with_part(list: &str, name: &str, v: Option<u32>) -> String {
    let mut out: Vec<String> = list
        .split(';')
        .filter(|p| !p.trim().is_empty())
        .filter(|p| {
            let n = p.split_once('=').map_or(*p, |p| p.0);
            !n.trim().eq_ignore_ascii_case(name)
        })
        .map(str::to_string)
        .collect();
    if let Some(v) = v {
        out.push(format!("{name}={v}"));
    }
    match out.is_empty() {
        true => String::new(),
        false => out.join(";") + ";",
    }
}

// --- The graphics card of an app ------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gpu {
    /// Windows decides.
    Auto = 0,
    Saving = 1,
    Fast = 2,
}

/// An app with choices of its own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AppChoice {
    /// Its program, or a packaged app's id.
    pub app: String,
    pub gpu: Gpu,
    /// Windows may run it in a borderless window when it fills the screen.
    pub fullscreen_optimizations: bool,
}

/// The apps the user chose something for.
pub fn apps() -> Vec<AppChoice> {
    let mut v: Vec<AppChoice> = Vec::new();
    for x in registry::values(&key(GPU)).unwrap_or_default() {
        if x.name.is_empty() || x.name == GLOBAL || x.kind != Kind::Text {
            continue;
        }
        if let Some(n) = part(&x.text(), "GpuPreference") {
            let gpu = match n {
                1 => Gpu::Saving,
                2 => Gpu::Fast,
                _ => Gpu::Auto,
            };
            v.push(AppChoice {
                app: x.name,
                gpu,
                fullscreen_optimizations: true,
            });
        }
    }
    for x in registry::values(&key(LAYERS)).unwrap_or_default() {
        if x.kind != Kind::Text || !x.text().split(' ').any(|l| l == NO_FULLSCREEN) {
            continue;
        }
        match v.iter_mut().find(|a| a.app.eq_ignore_ascii_case(&x.name)) {
            Some(a) => a.fullscreen_optimizations = false,
            None => v.push(AppChoice {
                app: x.name,
                gpu: Gpu::Auto,
                fullscreen_optimizations: false,
            }),
        }
    }
    v.sort_by_cached_key(|a| {
        let name = a.app.rsplit('\\').next().unwrap_or_default();
        name.to_lowercase()
    });
    v
}

pub fn set_gpu(app: &str, gpu: Gpu) -> crate::Result<()> {
    let list = with_part(&text(GPU, app), "GpuPreference", Some(gpu as u32));
    set_text(GPU, app, &list)
}

/// Forgets what was chosen for an app, so that Windows decides again.
pub fn forget(app: &str) -> crate::Result<()> {
    let list = with_part(&text(GPU, app), "GpuPreference", None);
    set_text(GPU, app, &list)?;
    set_fullscreen_optimizations(app, true)
}

/// The compatibility layers "~ A B" with or without one.
fn with_layer(layers: &str, layer: &str, on: bool) -> String {
    let mut v: Vec<&str> = layers
        .split_whitespace()
        .filter(|l| *l != "~" && *l != layer)
        .collect();
    if on {
        v.push(layer);
    }
    match v.is_empty() {
        true => String::new(),
        false => format!("~ {}", v.join(" ")),
    }
}

pub fn set_fullscreen_optimizations(app: &str, on: bool) -> crate::Result<()> {
    let was = text(LAYERS, app);
    if was.is_empty() && on {
        return Ok(());
    }
    set_text(LAYERS, app, &with_layer(&was, NO_FULLSCREEN, !on))
}

// --- For all games --------------------------------------------------------------------------

/// A switch for all games.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    /// What is in the background steps back while a game runs.
    GameMode,
    /// Older games in a window are shown without a detour (less delay, HDR).
    WindowedGames,
    /// A variable refresh rate also for games that don't ask for one.
    VariableRefresh,
    AutoHdr,
    /// Clips and recordings through the Game Bar.
    Capture,
    /// The last minutes are recorded all the time.
    Background,
    /// The controller's big button opens the Game Bar.
    ControllerButton,
}

/// How a switch is now; `None` when Windows' page was never used for it (what Windows then
/// does is in [`usual`]).
pub fn get(s: Switch) -> Option<bool> {
    let global = |n| part(&text(GPU, GLOBAL), n).map(|v| v != 0);
    match s {
        Switch::GameMode => flag(GAME_BAR, "AutoGameModeEnabled"),
        Switch::WindowedGames => global("SwapEffectUpgradeEnable"),
        Switch::VariableRefresh => global("VRROptimizeEnable"),
        Switch::AutoHdr => global("AutoHDREnable"),
        // Either of them keeps it off.
        Switch::Capture => match (
            flag(DVR, "AppCaptureEnabled"),
            flag(STORE, "GameDVR_Enabled"),
        ) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (a, b) => a.or(b),
        },
        Switch::Background => flag(DVR, "HistoricalCaptureEnabled"),
        Switch::ControllerButton => flag(GAME_BAR, "UseNexusForGameBarEnabled"),
    }
}

/// What Windows does as it comes.
pub fn usual(s: Switch) -> bool {
    matches!(
        s,
        Switch::GameMode | Switch::Capture | Switch::ControllerButton
    )
}

pub fn set(s: Switch, on: bool) -> crate::Result<()> {
    let global = |n| {
        let list = with_part(&text(GPU, GLOBAL), n, Some(on as u32));
        set_text(GPU, GLOBAL, &list)
    };
    match s {
        Switch::GameMode => set_flag(GAME_BAR, "AutoGameModeEnabled", on),
        Switch::WindowedGames => global("SwapEffectUpgradeEnable"),
        Switch::VariableRefresh => global("VRROptimizeEnable"),
        Switch::AutoHdr => global("AutoHDREnable"),
        Switch::Capture => {
            set_flag(DVR, "AppCaptureEnabled", on)?;
            set_flag(STORE, "GameDVR_Enabled", on)?;
            match on {
                true => Ok(()),
                false => set_flag(DVR, "HistoricalCaptureEnabled", false),
            }
        }
        Switch::Background => {
            if on {
                set(Switch::Capture, true)?;
            }
            set_flag(DVR, "HistoricalCaptureEnabled", on)
        }
        Switch::ControllerButton => set_flag(GAME_BAR, "UseNexusForGameBarEnabled", on),
    }
}

// --- Hardware-accelerated GPU scheduling ----------------------------------------------------

/// A graphics card: whether it can schedule its work itself, and whether it does.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Scheduling {
    pub card: String,
    pub able: bool,
    pub on: bool,
}

/// Every graphics card that says.
pub fn scheduling() -> Vec<Scheduling> {
    crate::sysinfo::gpus()
        .into_iter()
        .filter_map(|g| {
            let caps = caps(g.luid)?;
            Some(Scheduling {
                card: g.name,
                able: caps & 1 != 0,
                on: caps & 2 != 0,
            })
        })
        .collect()
}

/// `D3DKMT_WDDM_2_7_CAPS`: bit 0 "HwSchSupported", bit 1 "HwSchEnabled".
fn caps(luid: i64) -> Option<u32> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: LUID {
            LowPart: luid as u32,
            HighPart: (luid >> 32) as i32,
        },
        hAdapter: 0,
    };
    let mut value = 0u32;
    // SAFETY: the structures outlive their calls; the query gets the 32 bits it documents;
    // the adapter is closed once.
    unsafe {
        D3DKMTOpenAdapterFromLuid(&mut open).ok().ok()?;
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: open.hAdapter,
            Type: KMTQAITYPE_WDDM_2_7_CAPS,
            pPrivateDriverData: (&raw mut value).cast(),
            PrivateDriverDataSize: size_of::<u32>() as u32,
        };
        let r = D3DKMTQueryAdapterInfo(&mut query);
        let close = D3DKMT_CLOSEADAPTER {
            hAdapter: open.hAdapter,
        };
        let _ = D3DKMTCloseAdapter(&close);
        r.ok().ok()?;
    }
    Some(value)
}

/// What was chosen for it, which Windows goes by from its next start.
pub fn scheduling_chosen() -> Option<bool> {
    let k = Key::new(
        Root::LocalMachine,
        r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
    );
    match registry::value(&k, "HwSchMode").ok().flatten()?.number()? {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Chooses it. Administrators only.
pub fn set_scheduling(on: bool) -> crate::Result<()> {
    let v: u32 = if on { 2 } else { 1 };
    // SAFETY: NUL-terminated names; the value and its length go together.
    match unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers"),
            w!("HwSchMode"),
            REG_DWORD.0,
            Some((&raw const v).cast()),
            size_of::<u32>() as u32,
        )
    } {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_keep_what_is_not_changed() {
        let l = "AppStatus=1;AutoHDREnable=2097;";
        assert_eq!(part(l, "autohdrenable"), Some(2097));
        assert_eq!(part(l, "GpuPreference"), None);
        let set = with_part(l, "GpuPreference", Some(2));
        assert_eq!(set, "AppStatus=1;AutoHDREnable=2097;GpuPreference=2;");
        assert_eq!(with_part(&set, "GpuPreference", None), l);
        assert_eq!(with_part("GpuPreference=2;", "GpuPreference", None), "");
        let l = with_layer("~ HIGHDPIAWARE", NO_FULLSCREEN, true);
        assert_eq!(l, format!("~ HIGHDPIAWARE {NO_FULLSCREEN}"));
        assert_eq!(with_layer(&l, NO_FULLSCREEN, false), "~ HIGHDPIAWARE");
        assert_eq!(
            with_layer(&format!("~ {NO_FULLSCREEN}"), NO_FULLSCREEN, false),
            ""
        );
    }

    /// Reads only.
    #[test]
    fn reads_this_pc() {
        for a in apps() {
            assert!(!a.app.is_empty());
        }
        for s in scheduling() {
            assert!(s.able || !s.on, "{s:?}");
        }
    }
}
