//! Power plans in full: every setting of a plan with its choices or range, plans of the user's
//! own, the devices that may wake the PC, the battery's wear, hibernation and fast startup.
//! What Windows' Power Options showed ([`crate::power`] has what is needed every day).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerenumerate>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerreadpossiblefriendlyname>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerreadsettingattributes>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerwritesettingattributes>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerreadacdefaultindex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerduplicatescheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerrestoreindividualdefaultpowerscheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerimportpowerscheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-devicepowerenumdevices>
//! - <https://learn.microsoft.com/en-us/windows/win32/power/ioctl-battery-query-information>
//! - <https://learn.microsoft.com/en-us/windows/configuration/unified-write-filter/hibernate-once-resume-many-horm>
//!   (where `HiberbootEnabled`, fast startup, is)

use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::{
    ACCESS_INDIVIDUAL_SETTING, ACCESS_SUBGROUP, BATTERY_INFORMATION, BATTERY_QUERY_INFORMATION,
    BatteryInformation, DEVICEPOWER_CLEAR_WAKEENABLED, DEVICEPOWER_FILTER_DEVICES_PRESENT,
    DEVICEPOWER_FILTER_WAKEENABLED, DEVICEPOWER_FILTER_WAKEPROGRAMMABLE,
    DEVICEPOWER_SET_WAKEENABLED, DevicePowerClose, DevicePowerEnumDevices, DevicePowerOpen,
    DevicePowerSetDeviceState, GUID_DEVICE_BATTERY, IOCTL_BATTERY_QUERY_INFORMATION,
    IOCTL_BATTERY_QUERY_TAG, PDCAP_WAKE_FROM_S1_SUPPORTED, PDCAP_WAKE_FROM_S2_SUPPORTED,
    PDCAP_WAKE_FROM_S3_SUPPORTED, POWER_DATA_ACCESSOR, PowerCanRestoreIndividualDefaultPowerScheme,
    PowerDeleteScheme, PowerDuplicateScheme, PowerEnumerate, PowerImportPowerScheme,
    PowerIsSettingRangeDefined, PowerReadACDefaultIndex, PowerReadACValueIndex,
    PowerReadDCDefaultIndex, PowerReadDCValueIndex, PowerReadDescription, PowerReadFriendlyName,
    PowerReadPossibleFriendlyName, PowerReadSettingAttributes, PowerReadValueIncrement,
    PowerReadValueMax, PowerReadValueMin, PowerReadValueUnitsSpecifier,
    PowerRestoreIndividualDefaultPowerScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
    PowerWriteDescription, PowerWriteFriendlyName, PowerWriteSettingAttributes,
};
pub use windows::core::GUID;
use windows::core::PCWSTR;

use crate::hw::dev;

/// The settings of no group (`NO_SUBGROUP_GUID`, winnt.h).
const NO_GROUP: GUID = GUID::from_u128(0xfea3413e_7e05_4911_9a71_700331f1c294);
/// Windows hides it (`POWER_ATTRIBUTE_HIDE`, powrprof.h).
const HIDDEN: u32 = 1;
/// "Ultimate Performance", which every Windows has but shows only on workstations.
pub const ULTIMATE: GUID = GUID::from_u128(0xe9a42b02_d5df_448d_aa00_03f14749eb61);
/// Which of Windows' three kinds a plan is (`GUID_POWERSCHEME_PERSONALITY`, winnt.h): its
/// values are the places in [`KINDS`].
const PERSONALITY: GUID = GUID::from_u128(0x245d8541_3943_4422_b025_13a784f679b7);
/// "Power saver", "High performance" and "Balanced" (`GUID_MAX_POWER_SAVINGS`,
/// `GUID_MIN_POWER_SAVINGS`, `GUID_TYPICAL_POWER_SAVINGS`, winnt.h).
const KINDS: [GUID; 3] = [
    GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a),
    GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c),
    crate::power::BALANCED,
];

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Choices(Vec<String>),
    Range {
        least: u32,
        most: u32,
        step: u32,
        /// "Seconds", "%".
        unit: String,
    },
}

/// One setting of a plan.
#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub group: GUID,
    pub id: GUID,
    pub name: String,
    pub about: String,
    /// Windows' own window doesn't show it.
    pub hidden: bool,
    pub kind: Kind,
    /// Plugged in, and on battery.
    pub ac: u32,
    pub dc: u32,
    /// What Windows has for a plan of this kind, the same two.
    pub usual: Option<(u32, u32)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    pub name: String,
    pub items: Vec<Item>,
}

fn check(r: WIN32_ERROR) -> crate::Result<()> {
    match r {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

/// Reads a text by the "how long is it, then read it" pattern.
fn text(f: impl Fn(Option<*mut u8>, *mut u32) -> WIN32_ERROR) -> Option<String> {
    let mut size = 0u32;
    let _ = f(None, &mut size);
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    size = (buf.len() * 2) as u32;
    if f(Some(buf.as_mut_ptr().cast()), &mut size) != ERROR_SUCCESS {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n])).filter(|s| !s.is_empty())
}

fn ids(plan: &GUID, group: Option<&GUID>, what: POWER_DATA_ACCESSOR) -> Vec<GUID> {
    let mut out = Vec::new();
    for i in 0.. {
        let mut g = GUID::zeroed();
        let mut size = size_of::<GUID>() as u32;
        // SAFETY: GUIDs outlive the call; the buffer is one GUID, `size` bytes.
        let r = unsafe {
            PowerEnumerate(
                None,
                Some(plan),
                group.map(|g| g as *const GUID),
                what,
                i,
                Some((&mut g as *mut GUID).cast()),
                &mut size,
            )
        };
        if r != ERROR_SUCCESS {
            break; // ERROR_NO_MORE_ITEMS
        }
        out.push(g);
    }
    out
}

/// Which of [`KINDS`] a plan is, plugged in and on battery.
fn kinds_of(plan: &GUID) -> (GUID, GUID) {
    let (mut ac, mut dc) = (2u32, 2u32);
    // SAFETY: GUIDs outlive the calls; the out-pointers are locals.
    unsafe {
        let g = Some(&NO_GROUP as *const GUID);
        let s = Some(&PERSONALITY as *const GUID);
        let _ = PowerReadACValueIndex(None, Some(plan), g, s, &mut ac);
        let _ = PowerReadDCValueIndex(None, Some(plan), g, s, &mut dc);
    }
    let of = |n: u32| *KINDS.get(n as usize).unwrap_or(&crate::power::BALANCED);
    (of(ac), of(dc))
}

/// What Windows has for a setting in plans of these kinds.
fn usual(kinds: &(GUID, GUID), group: &GUID, id: &GUID) -> Option<(u32, u32)> {
    let (mut ac, mut dc) = (0, 0);
    // SAFETY: GUIDs outlive the calls; the out-pointers are locals.
    let ok = unsafe {
        PowerReadACDefaultIndex(None, &kinds.0, Some(group), id, &mut ac) == ERROR_SUCCESS.0
            && PowerReadDCDefaultIndex(None, &kinds.1, Some(group), id, &mut dc) == ERROR_SUCCESS.0
    };
    ok.then_some((ac, dc))
}

fn item(plan: &GUID, kinds: &(GUID, GUID), group: &GUID, id: &GUID) -> Option<Item> {
    let (g, s) = (Some(group as *const GUID), Some(id as *const GUID));
    // SAFETY: in all of these the GUIDs outlive the call; buffers are as `text` passes them;
    // out-pointers are locals.
    unsafe {
        let name = text(|b, n| PowerReadFriendlyName(None, Some(plan), g, s, b, n))?;
        let about = text(|b, n| PowerReadDescription(None, Some(plan), g, s, b, n));
        let (mut ac, mut dc) = (0, 0);
        if PowerReadACValueIndex(None, Some(plan), g, s, &mut ac) != ERROR_SUCCESS {
            return None;
        }
        let _ = PowerReadDCValueIndex(None, Some(plan), g, s, &mut dc);
        let kind = if PowerIsSettingRangeDefined(g, s) != 0 {
            let (mut least, mut most, mut step) = (0, 0, 0);
            let _ = PowerReadValueMin(None, g, s, &mut least);
            let _ = PowerReadValueMax(None, g, s, &mut most);
            let _ = PowerReadValueIncrement(None, g, s, &mut step);
            let unit = text(|b, n| PowerReadValueUnitsSpecifier(None, g, s, b, n));
            Kind::Range {
                least,
                most,
                step: step.max(1),
                unit: unit.unwrap_or_default(),
            }
        } else {
            let one = |i| text(|b, n| PowerReadPossibleFriendlyName(None, g, s, i, b, n));
            let all: Vec<String> = (0..64).map_while(one).collect();
            if all.is_empty() {
                return None; // neither: nothing a person could set
            }
            Kind::Choices(all)
        };
        Some(Item {
            group: *group,
            id: *id,
            name,
            about: about.unwrap_or_default(),
            hidden: PowerReadSettingAttributes(g, s) & HIDDEN != 0,
            kind,
            ac,
            dc,
            usual: usual(kinds, group, id),
        })
    }
}

/// Every setting of a plan that has a name, by group; hidden ones too. Reads the registry a
/// thousand times over: worker threads only.
pub fn settings(plan: &GUID) -> Vec<Section> {
    let mut out = Vec::new();
    let groups = ids(plan, None, ACCESS_SUBGROUP);
    let kinds = kinds_of(plan);
    for group in core::iter::once(&NO_GROUP).chain(&groups) {
        let g = Some(group as *const GUID);
        // SAFETY: as in `item`.
        let name = text(|b, n| unsafe { PowerReadFriendlyName(None, Some(plan), g, None, b, n) });
        let items: Vec<Item> = ids(plan, Some(group), ACCESS_INDIVIDUAL_SETTING)
            .iter()
            .filter_map(|id| item(plan, &kinds, group, id))
            .collect();
        if items.is_empty() || out.iter().any(|s: &Section| s.items[0].group == *group) {
            continue;
        }
        let name = match *group == NO_GROUP {
            true => "General".into(),
            false => name.unwrap_or_else(|| "Other".into()),
        };
        out.push(Section { name, items });
    }
    out
}

/// A value of a setting: its group and itself, whether on battery, and the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Value {
    pub group: GUID,
    pub id: GUID,
    pub battery: bool,
    pub value: u32,
}

/// Sets a setting of a plan, for when it is plugged in or on battery.
pub fn set(plan: &GUID, i: &Item, battery: bool, value: u32) -> crate::Result<()> {
    let (group, id) = (i.group, i.id);
    set_all(
        plan,
        &[Value {
            group,
            id,
            battery,
            value,
        }],
    )
}

/// Sets several. What can't be set is passed over, and the first reason why is returned in
/// the end.
pub fn set_all(plan: &GUID, values: &[Value]) -> crate::Result<()> {
    let mut wrong = Ok(());
    for v in values {
        let (g, s) = (Some(&v.group as *const GUID), Some(&v.id as *const GUID));
        // SAFETY: GUIDs outlive the calls.
        let r = unsafe {
            match v.battery {
                true => WIN32_ERROR(PowerWriteDCValueIndex(None, plan, g, s, v.value)),
                false => PowerWriteACValueIndex(None, plan, g, s, v.value),
            }
        };
        wrong = wrong.and(check(r));
    }
    apply(plan).and(wrong)
}

/// Windows' own window (and `powercfg`) shows a setting, or hides it. For all plans at once;
/// administrators only.
pub fn set_hidden(group: &GUID, id: &GUID, hidden: bool) -> crate::Result<()> {
    // SAFETY: GUIDs outlive the calls.
    check(unsafe {
        let now = PowerReadSettingAttributes(Some(group), Some(id));
        let to = if hidden { now | HIDDEN } else { now & !HIDDEN };
        PowerWriteSettingAttributes(Some(group), Some(id), to)
    })
}

/// "0e796bdb-100d-47d6-a2d5-f7d2daa51f51".
pub fn id_text(id: &GUID) -> String {
    format!("{id:?}").to_lowercase()
}

pub fn parse_id(text: &str) -> Option<GUID> {
    let t = text.trim().trim_start_matches('{').trim_end_matches('}');
    GUID::try_from(t).ok()
}

/// What was written to the plan in use counts once it is made the one in use again.
fn apply(plan: &GUID) -> crate::Result<()> {
    match crate::power::active_guid() == Some(*plan) {
        true => crate::power::set_plan(plan),
        false => Ok(()),
    }
}

/// Takes a GUID that Windows allocated.
fn taken(r: WIN32_ERROR, p: *mut GUID) -> crate::Result<GUID> {
    check(r)?;
    if p.is_null() {
        return Err(crate::Error::empty());
    }
    // SAFETY: a LocalAlloc'd GUID, read once and freed once.
    unsafe {
        let g = *p;
        let _ = LocalFree(Some(HLOCAL(p.cast())));
        Ok(g)
    }
}

/// Makes a copy of a plan and gives it a name.
pub fn duplicate(plan: &GUID, name: &str) -> crate::Result<GUID> {
    let mut p = core::ptr::null_mut();
    // SAFETY: an out-pointer to a local, which Windows fills with an allocation.
    let r = unsafe { PowerDuplicateScheme(None, plan, &mut p) };
    let new = taken(r, p)?;
    rename(&new, name)?;
    Ok(new)
}

/// Adds Windows' "Ultimate Performance".
pub fn ultimate() -> crate::Result<GUID> {
    let mut p = core::ptr::null_mut();
    // SAFETY: as in `duplicate`.
    let r = unsafe { PowerDuplicateScheme(None, &ULTIMATE, &mut p) };
    taken(r, p)
}

/// A NUL-terminated UTF-16 text in bytes.
fn bytes(text: &str) -> Vec<u8> {
    let w = crate::wide(text);
    w.iter().flat_map(|c| c.to_le_bytes()).collect()
}

pub fn rename(plan: &GUID, name: &str) -> crate::Result<()> {
    // SAFETY: the GUID outlives the call; the buffer is a NUL-terminated UTF-16 text.
    check(unsafe { PowerWriteFriendlyName(None, plan, None, None, &bytes(name)) })
}

/// What a plan says about itself.
pub fn about(plan: &GUID) -> String {
    // SAFETY: the GUID outlives the call; buffers are as `text` passes them.
    let about = text(|b, n| unsafe { PowerReadDescription(None, Some(plan), None, None, b, n) });
    about.unwrap_or_default()
}

pub fn set_about(plan: &GUID, about: &str) -> crate::Result<()> {
    // SAFETY: as in `rename`.
    check(unsafe { PowerWriteDescription(None, plan, None, None, &bytes(about)) })
}

/// It came with Windows: "Balanced", "High performance", "Power saver".
pub fn of_windows(plan: &GUID) -> bool {
    KINDS.contains(plan)
}

/// Deletes a plan, which must not be the one in use.
pub fn delete(plan: &GUID) -> crate::Result<()> {
    // SAFETY: the GUID outlives the call.
    check(unsafe { PowerDeleteScheme(None, plan) })
}

/// It is one of Windows' own, which can be as it was at first again.
pub fn can_reset(plan: &GUID) -> bool {
    // SAFETY: the GUID outlives the call.
    unsafe { PowerCanRestoreIndividualDefaultPowerScheme(plan) == ERROR_SUCCESS }
}

pub fn reset(plan: &GUID) -> crate::Result<()> {
    // SAFETY: the GUID outlives the call.
    check(unsafe { PowerRestoreIndividualDefaultPowerScheme(plan) })?;
    apply(plan)
}

/// Adds a plan from a file.
pub fn import(file: &Path) -> crate::Result<GUID> {
    let w = crate::wide(&file.to_string_lossy());
    let mut p = core::ptr::null_mut();
    // SAFETY: a NUL-terminated path; an out-pointer that Windows fills with an allocation.
    let r = unsafe { PowerImportPowerScheme(None, PCWSTR(w.as_ptr()), &mut p) };
    taken(r, p)
}

/// Writes a plan into a file. There is no function for it: Windows' own tool does it.
/// <https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/powercfg-command-line-options>
pub fn export(plan: &GUID, file: &Path) -> crate::Result<()> {
    use crate::elevated::{error_of, quietly, quoted, system32};
    let args = format!("/export {} {plan:?}", quoted(&file.to_string_lossy()));
    error_of(quietly(&system32("powercfg.exe"), &args)?)
}

// --- Waking -----------------------------------------------------------------------------------

/// A device that can wake the PC.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Waker {
    pub name: String,
    pub may: bool,
}

fn device_names(filter: u32) -> Vec<String> {
    let can = PDCAP_WAKE_FROM_S1_SUPPORTED.0
        | PDCAP_WAKE_FROM_S2_SUPPORTED.0
        | PDCAP_WAKE_FROM_S3_SUPPORTED.0;
    let mut out = Vec::new();
    for i in 0..512 {
        let mut buf = [0u16; 512];
        let mut size = size_of_val(&buf) as u32;
        // SAFETY: the buffer and its size are passed together.
        let ok = unsafe {
            DevicePowerEnumDevices(
                i,
                DEVICEPOWER_FILTER_DEVICES_PRESENT | filter,
                can,
                Some(buf.as_mut_ptr().cast()),
                &mut size,
            )
        };
        if ok == 0 {
            break;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..n]);
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The devices that can be told whether they may wake the PC.
pub fn wakers() -> Vec<Waker> {
    // SAFETY: opened and closed on this thread, around what reads the list.
    if unsafe { DevicePowerOpen(None) } == 0 {
        return Vec::new();
    }
    let may = device_names(DEVICEPOWER_FILTER_WAKEENABLED);
    let all = device_names(DEVICEPOWER_FILTER_WAKEPROGRAMMABLE);
    // SAFETY: as above.
    unsafe { DevicePowerClose() };
    let mut out: Vec<Waker> = all
        .into_iter()
        .map(|name| Waker {
            may: may.contains(&name),
            name,
        })
        .collect();
    out.sort_by_key(|w| (!w.may, w.name.to_lowercase()));
    out
}

/// Lets a device wake the PC, or not. Administrators only.
pub fn set_waker(name: &str, may: bool) -> crate::Result<()> {
    let w = crate::wide(name);
    let how = match may {
        true => DEVICEPOWER_SET_WAKEENABLED,
        false => DEVICEPOWER_CLEAR_WAKEENABLED,
    };
    // SAFETY: a NUL-terminated name; no data goes with it.
    check(WIN32_ERROR(unsafe {
        DevicePowerSetDeviceState(PCWSTR(w.as_ptr()), how, None)
    }))
}

// --- Keeping the PC awake ---------------------------------------------------------------------

/// Something that keeps the PC awake.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request {
    /// "DISPLAY", "SYSTEM" and so on.
    pub what: String,
    /// The program, device or service.
    pub who: String,
    pub why: String,
}

/// Reads what `powercfg /requests` says: sections of "[KIND] who" with a reason under it.
pub fn parse_requests(text: &str) -> Vec<Request> {
    let mut out: Vec<Request> = Vec::new();
    let mut what = String::new();
    let mut open = false;
    for line in text.lines().map(str::trim) {
        let head = line.strip_suffix(':').filter(|h| {
            !h.is_empty() && h.chars().all(|c| c.is_uppercase() || c == ' ') && !h.starts_with('[')
        });
        if let Some(h) = head {
            what = h.to_string();
            open = false;
        } else if line.is_empty() {
            open = false;
        } else if let Some((_, who)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            let who = who.trim();
            out.push(Request {
                what: what.clone(),
                who: who.rsplit('\\').next().unwrap_or(who).to_string(),
                why: String::new(),
            });
            open = true;
        } else if let (true, Some(r)) = (open, out.last_mut()) {
            if !r.why.is_empty() {
                r.why.push(' ');
            }
            r.why.push_str(line);
        }
    }
    out
}

/// What keeps the PC awake. Administrators only. There is no function for it: Windows' own
/// tool says it.
pub fn requests() -> std::io::Result<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new(crate::elevated::system32("powercfg.exe"))
        .arg("/requests")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(std::process::Stdio::null())
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// --- Hibernation ------------------------------------------------------------------------------

/// How large the file for hibernation is; `None` when there is none.
pub fn hibernation_file() -> Option<u64> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    // The file itself can't be opened, but its folder says what is in it.
    let list = std::fs::read_dir(format!(r"{drive}\")).ok()?;
    let file = list
        .flatten()
        .find(|e| e.file_name().eq_ignore_ascii_case("hiberfil.sys"))?;
    Some(file.metadata().ok()?.len())
}

fn hiberboot() -> crate::registry::Key {
    crate::registry::Key::new(
        crate::registry::Root::LocalMachine,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Power",
    )
}

/// The PC starts faster by hibernating Windows itself when it shuts down.
pub fn fast_startup() -> Option<bool> {
    let v = crate::registry::value(&hiberboot(), "HiberbootEnabled").ok()??;
    Some(v.number()? != 0)
}

/// Administrators only.
pub fn set_fast_startup(on: bool) -> crate::Result<()> {
    crate::registry::set(
        &hiberboot(),
        &crate::registry::Value {
            name: "HiberbootEnabled".into(),
            kind: crate::registry::Kind::Number,
            data: u32::from(on).to_le_bytes().to_vec(),
        },
    )
}

// --- The battery ------------------------------------------------------------------------------

/// What a battery held when it was new, what it holds now, and how often it was charged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wear {
    pub designed: u32,
    pub full: u32,
    /// `None` when it doesn't count.
    pub cycles: Option<u32>,
}

impl Wear {
    /// How much is left of it, percent.
    pub fn health(&self) -> u32 {
        (u64::from(self.full) * 100 / u64::from(self.designed.max(1))).min(100) as u32
    }
}

pub fn batteries() -> Vec<Wear> {
    let all = dev::interfaces(&GUID_DEVICE_BATTERY);
    all.iter().filter_map(|p| battery(p)).collect()
}

fn battery(path: &str) -> Option<Wear> {
    let d = dev::Device::open(path, dev::GENERIC_READ | dev::GENERIC_WRITE).ok()?;
    let mut tag = [0u8; 4];
    // How long to wait for one: not at all.
    d.ask(IOCTL_BATTERY_QUERY_TAG, &[0u8; 4], &mut tag).ok()?;
    if tag == [0; 4] {
        return None;
    }
    // BATTERY_QUERY_INFORMATION: the tag, what about it, and nothing.
    let mut ask = [0u8; size_of::<BATTERY_QUERY_INFORMATION>()];
    ask[..4].copy_from_slice(&tag);
    ask[4..8].copy_from_slice(&BatteryInformation.0.to_le_bytes());
    let mut out = [0u8; size_of::<BATTERY_INFORMATION>()];
    let n = d
        .ask(IOCTL_BATTERY_QUERY_INFORMATION, &ask, &mut out)
        .ok()?;
    if n < out.len() {
        return None;
    }
    let word = |at| crate::hw::le_u32(&out, at);
    let w = Wear {
        designed: word(12)?,
        full: word(16)?,
        cycles: word(32).filter(|c| *c > 0),
    };
    (w.designed > 0 && w.designed != u32::MAX).then_some(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads.
    #[test]
    fn reads_every_setting() {
        let plan = crate::power::active_guid().unwrap();
        let all = settings(&plan);
        assert!(!all.is_empty());
        let items: Vec<&Item> = all.iter().flat_map(|s| &s.items).collect();
        assert!(items.iter().any(|i| matches!(i.kind, Kind::Choices(_))));
        assert!(items.iter().any(|i| matches!(i.kind, Kind::Range { .. })));
        assert!(items.iter().any(|i| i.usual.is_some()));
        assert_eq!(parse_id(&id_text(&plan)), Some(plan));
        assert_eq!(parse_id("{nope}"), None);
        eprintln!(
            "{:?}, {} of {} not as usual",
            about(&plan),
            items
                .iter()
                .filter(|i| i.usual.is_some_and(|u| u.0 != i.ac))
                .count(),
            items.len()
        );
        for s in &all {
            eprintln!("{}: {}", s.name, s.items.len());
            for i in s.items.iter().filter(|i| !i.hidden) {
                eprintln!("  {} = {} / {} {:?}", i.name, i.ac, i.dc, i.kind);
            }
        }
        eprintln!("{:?}\n{:?}", wakers(), batteries());
        eprintln!("{:?} {:?}", hibernation_file(), fast_startup());
    }

    #[test]
    fn reads_requests() {
        let text = "DISPLAY:\r\nNone.\r\n\r\nSYSTEM:\r\n[DRIVER] Realtek Audio (HDAUDIO\\FUNC_01)\r\n\
                    An audio stream is currently in use.\r\n[PROCESS] \\Device\\HarddiskVolume3\\x\\chrome.exe\r\n\
                    Playing audio\r\n\r\nEXECUTION:\r\nNone.\r\n";
        let r = parse_requests(text);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].what, "SYSTEM");
        assert_eq!(r[1].who, "chrome.exe");
        assert_eq!(r[1].why, "Playing audio");
        assert!(parse_requests("").is_empty());
    }

    #[test]
    fn says_how_worn_a_battery_is() {
        let w = Wear {
            designed: 50_000,
            full: 41_000,
            cycles: None,
        };
        assert_eq!(w.health(), 82);
    }
}
