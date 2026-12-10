//! Devices: what is connected, its driver and its trouble, by the configuration manager
//! (what Device Manager shows), and turning a device on or off or uninstalling it, which
//! needs administrator rights.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_id_listw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_status>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_disable_devnode>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-diuninstalldevice>
//!
//! Everything here may take a while: call it from a worker thread.

use std::collections::HashMap;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_DISABLE_PERSIST, CM_Disable_DevNode, CM_Enable_DevNode,
    CM_GETIDLIST_FILTER_NONE, CM_GETIDLIST_FILTER_PRESENT, CM_Get_Class_PropertyW,
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_FLAGS, CM_LOCATE_DEVNODE_NORMAL,
    CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CM_MapCrToWin32Err, CM_PROB,
    CM_REENUMERATE_SYNCHRONOUS, CM_Reenumerate_DevNode, CONFIGRET, CR_BUFFER_SMALL,
    CR_NEED_RESTART, CR_SUCCESS, DN_DISABLEABLE, DN_HAS_PROBLEM, DN_NO_SHOW_IN_DM, DN_STARTED,
    DiRollbackDriver, DiUninstallDevice, ROLLBACK_FLAG_NO_UI, SP_DEVINFO_DATA,
    SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList, SetupDiOpenDeviceInfoW,
    UPDATEDRIVERFORPLUGANDPLAYDEVICES_FLAGS, UpdateDriverForPlugAndPlayDevicesW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_Class, DEVPKEY_Device_ClassGuid, DEVPKEY_Device_CompatibleIds,
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_DriverDate, DEVPKEY_Device_DriverInfPath,
    DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPKEY_Device_EnumeratorName,
    DEVPKEY_Device_FriendlyName, DEVPKEY_Device_HardwareIds, DEVPKEY_Device_LocationInfo,
    DEVPKEY_Device_Manufacturer, DEVPKEY_Device_Parent, DEVPKEY_Device_Service,
    DEVPKEY_DeviceClass_Name, DEVPKEY_DeviceClass_NoDisplayClass, DEVPKEY_NAME, DEVPROPTYPE,
};
use windows::Win32::Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS, HWND, WIN32_ERROR};
use windows::core::{BOOL, GUID, PCWSTR};

/// A device's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Working,
    /// Present, but nothing runs it and nothing is wrong (a device without a driver that
    /// needs none).
    Idle,
    /// Turned off by the user.
    Disabled,
    /// A problem code of Windows' ([`problem_text`]).
    Problem(u32),
    /// Not connected now; Windows remembers it.
    Absent,
}

#[derive(Clone, Debug)]
pub struct Device {
    /// The device instance id, which everything else here takes.
    pub id: String,
    pub name: String,
    pub class: Class,
    pub state: State,
    /// Device Manager shows it only with "Show hidden devices".
    pub hidden: bool,
    /// Windows can turn it off.
    pub can_disable: bool,
}

/// A device class: its short name in Windows ("Net") and its name for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Class {
    pub key: String,
    pub name: String,
}

/// What the pane of a device shows.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub manufacturer: Option<String>,
    pub driver_provider: Option<String>,
    pub driver_version: Option<String>,
    /// A `FILETIME`.
    pub driver_date: Option<u64>,
    pub driver_inf: Option<String>,
    pub service: Option<String>,
    pub location: Option<String>,
    /// Name of the device it is connected to.
    pub parent: Option<String>,
    pub hardware_ids: Vec<String>,
    pub compatible_ids: Vec<String>,
}

/// What a change came to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Done {
    Now,
    AfterRestart,
}

const CM_PROB_NEED_RESTART: u32 = 14;
const CM_PROB_DISABLED: u32 = 22;

pub(crate) fn check(r: CONFIGRET) -> crate::Result<()> {
    if r == CR_SUCCESS {
        return Ok(());
    }
    const ERROR_GEN_FAILURE: u32 = 31;
    // SAFETY: a plain conversion.
    let code = unsafe { CM_MapCrToWin32Err(r, ERROR_GEN_FAILURE) };
    Err(crate::Error::from_hresult(WIN32_ERROR(code).to_hresult()))
}

pub(crate) fn locate(id: &str, flags: CM_LOCATE_DEVNODE_FLAGS) -> crate::Result<u32> {
    let w = crate::wide(id);
    let mut node = 0u32;
    // SAFETY: NUL-terminated id and out-pointer outlive the call.
    check(unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(w.as_ptr()), flags) })?;
    Ok(node)
}

/// Reads a property by the "read, and again with the size it asks for" pattern.
fn property(mut f: impl FnMut(Option<*mut u8>, *mut u32) -> CONFIGRET) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 512];
    for _ in 0..3 {
        let mut len = buf.len() as u32;
        let r = f(Some(buf.as_mut_ptr()), &mut len);
        if r == CR_SUCCESS {
            buf.truncate(len as usize);
            return Some(buf);
        }
        if r != CR_BUFFER_SMALL {
            return None;
        }
        buf.resize(len as usize, 0);
    }
    None
}

pub(crate) fn node_property(node: u32, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let mut kind = DEVPROPTYPE::default();
    property(|p, len| {
        // SAFETY: the buffer holds the number of bytes `len` points at; every pointer
        // outlives the call.
        unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, p, len, 0) }
    })
}

fn class_property(class: &GUID, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let mut kind = DEVPROPTYPE::default();
    property(|p, len| {
        // SAFETY: as in `node_property`.
        unsafe { CM_Get_Class_PropertyW(class, key, &mut kind, p, len, 0) }
    })
}

/// A property of a device, as Windows keeps it.
pub(crate) fn raw_property(id: &str, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    node_property(locate(id, CM_LOCATE_DEVNODE_PHANTOM).ok()?, key)
}

/// The strings of a NUL-separated UTF-16 property.
pub(crate) fn strings(b: &[u8]) -> Vec<String> {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    units
        .split(|&u| u == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn text(b: Option<Vec<u8>>) -> Option<String> {
    strings(&b?).into_iter().next()
}

pub(crate) fn guid(b: &[u8]) -> Option<GUID> {
    let b: &[u8; 16] = b.get(..16)?.try_into().ok()?;
    Some(GUID::from_values(
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u16::from_le_bytes([b[4], b[5]]),
        u16::from_le_bytes([b[6], b[7]]),
        [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
    ))
}

fn ids(flags: u32) -> crate::Result<Vec<String>> {
    for _ in 0..4 {
        let mut len = 0u32;
        // SAFETY: the out-pointer outlives the call; no filter.
        check(unsafe { CM_Get_Device_ID_List_SizeW(&mut len, PCWSTR::null(), flags) })?;
        let mut buf = vec![0u16; len as usize + 256];
        // SAFETY: the binding passes the buffer's length.
        let r = unsafe { CM_Get_Device_ID_ListW(PCWSTR::null(), &mut buf, flags) };
        if r == CR_BUFFER_SMALL {
            continue; // something was plugged in meanwhile
        }
        check(r)?;
        return Ok(buf
            .split(|&u| u == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect());
    }
    Err(crate::Error::empty())
}

/// The ids of the devices that are there now.
pub(crate) fn present_ids() -> crate::Result<Vec<String>> {
    ids(CM_GETIDLIST_FILTER_PRESENT)
}

/// Every device; also those that are not connected now when `absent`.
pub fn list(absent: bool) -> crate::Result<Vec<Device>> {
    let all = ids(if absent {
        CM_GETIDLIST_FILTER_NONE
    } else {
        CM_GETIDLIST_FILTER_PRESENT
    })?;
    // Name and whether it is hidden.
    let mut classes: HashMap<GUID, (String, bool)> = HashMap::new();
    let mut out = Vec::with_capacity(all.len());
    for id in all {
        let Ok(node) = locate(&id, CM_LOCATE_DEVNODE_PHANTOM) else {
            continue;
        };
        let get = |key: &DEVPROPKEY| text(node_property(node, key));
        let name = get(&DEVPKEY_Device_FriendlyName)
            .or_else(|| get(&DEVPKEY_Device_DeviceDesc))
            .or_else(|| get(&DEVPKEY_NAME))
            .unwrap_or_else(|| id.clone());
        let class_guid = node_property(node, &DEVPKEY_Device_ClassGuid).and_then(|b| guid(&b));
        let (class, class_hidden) = match class_guid {
            Some(g) => {
                let (name, hidden) = classes
                    .entry(g)
                    .or_insert_with(|| {
                        (
                            text(class_property(&g, &DEVPKEY_DeviceClass_Name)).unwrap_or_default(),
                            class_property(&g, &DEVPKEY_DeviceClass_NoDisplayClass)
                                .is_some_and(|b| b.first().is_some_and(|b| *b != 0)),
                        )
                    })
                    .clone();
                let key = get(&DEVPKEY_Device_Class).unwrap_or_else(|| name.clone());
                let name = if name.is_empty() { key.clone() } else { name };
                (Class { key, name }, hidden)
            }
            None => (
                Class {
                    key: "Unknown".into(),
                    name: "Other devices".into(),
                },
                false,
            ),
        };
        let mut flags = CM_DEVNODE_STATUS_FLAGS::default();
        let mut prob = CM_PROB::default();
        // SAFETY: both out-pointers outlive the call.
        let present =
            unsafe { CM_Get_DevNode_Status(&mut flags, &mut prob, node, 0) } == CR_SUCCESS;
        let has = |f: CM_DEVNODE_STATUS_FLAGS| flags.0 & f.0 != 0;
        let state = match () {
            _ if !present => State::Absent,
            _ if has(DN_HAS_PROBLEM) && prob.0 == CM_PROB_DISABLED => State::Disabled,
            _ if has(DN_HAS_PROBLEM) => State::Problem(prob.0),
            _ if has(DN_STARTED) => State::Working,
            _ => State::Idle,
        };
        let trouble = matches!(state, State::Problem(_));
        out.push(Device {
            id,
            name,
            class,
            state,
            hidden: !present || ((class_hidden || has(DN_NO_SHOW_IN_DM)) && !trouble),
            can_disable: has(DN_DISABLEABLE),
        });
    }
    out.sort_by_cached_key(|d| (d.class.name.to_lowercase(), d.name.to_lowercase()));
    Ok(out)
}

/// More about one device.
pub fn details(id: &str) -> crate::Result<Details> {
    let node = locate(id, CM_LOCATE_DEVNODE_PHANTOM)?;
    let get = |key: &DEVPROPKEY| text(node_property(node, key));
    let list = |key: &DEVPROPKEY| {
        node_property(node, key)
            .map(|b| strings(&b))
            .unwrap_or_default()
    };
    let parent = get(&DEVPKEY_Device_Parent).and_then(|p| {
        let n = locate(&p, CM_LOCATE_DEVNODE_PHANTOM).ok()?;
        text(node_property(n, &DEVPKEY_NAME))
    });
    let location = get(&DEVPKEY_Device_LocationInfo).or_else(|| {
        get(&DEVPKEY_Device_EnumeratorName).map(|e| match e.as_str() {
            "ROOT" | "SWD" | "SW" => "Software, not on a bus".to_string(),
            other => format!("On the {other} bus"),
        })
    });
    Ok(Details {
        manufacturer: get(&DEVPKEY_Device_Manufacturer),
        driver_provider: get(&DEVPKEY_Device_DriverProvider),
        driver_version: get(&DEVPKEY_Device_DriverVersion),
        driver_date: node_property(node, &DEVPKEY_Device_DriverDate)
            .and_then(|b| Some(u64::from_le_bytes(b.get(..8)?.try_into().ok()?))),
        driver_inf: get(&DEVPKEY_Device_DriverInfPath),
        service: get(&DEVPKEY_Device_Service),
        location,
        parent,
        hardware_ids: list(&DEVPKEY_Device_HardwareIds),
        compatible_ids: list(&DEVPKEY_Device_CompatibleIds),
    })
}

/// Whether there is a device of this id now.
pub fn is_there(id: &str) -> bool {
    locate(id, CM_LOCATE_DEVNODE_NORMAL).is_ok()
}

/// Looks for devices that were plugged in without Windows noticing.
pub fn rescan() -> crate::Result<()> {
    let mut root = 0u32;
    // SAFETY: no id means the root of the tree; the out-pointer outlives the call.
    check(unsafe { CM_Locate_DevNodeW(&mut root, PCWSTR::null(), CM_LOCATE_DEVNODE_NORMAL) })?;
    // SAFETY: a plain call on a device node.
    check(unsafe { CM_Reenumerate_DevNode(root, CM_REENUMERATE_SYNCHRONOUS) })
}

/// Turns a device on or off, also after restarts. Administrators only.
pub fn set_enabled(id: &str, on: bool) -> crate::Result<Done> {
    let node = locate(id, CM_LOCATE_DEVNODE_NORMAL)?;
    // SAFETY: plain calls on a device node.
    let r = unsafe {
        if on {
            CM_Enable_DevNode(node, 0)
        } else {
            CM_Disable_DevNode(node, CM_DISABLE_PERSIST)
        }
    };
    if r == CR_NEED_RESTART {
        return Ok(Done::AfterRestart);
    }
    check(r)?;
    // The device may only stop with the next restart, which its status then says.
    let mut flags = CM_DEVNODE_STATUS_FLAGS::default();
    let mut prob = CM_PROB::default();
    // SAFETY: both out-pointers outlive the call.
    let _ = unsafe { CM_Get_DevNode_Status(&mut flags, &mut prob, node, 0) };
    let waits = flags.0 & DN_HAS_PROBLEM.0 != 0 && prob.0 == CM_PROB_NEED_RESTART;
    Ok(if waits { Done::AfterRestart } else { Done::Now })
}

/// Removes a device and what Windows remembers of it; its driver package stays. It comes
/// back at the next scan if it is still connected. Administrators only.
pub fn uninstall(id: &str) -> crate::Result<Done> {
    let w = crate::wide(id);
    // SAFETY: the set is created, used and destroyed here; the id is NUL-terminated and
    // `data` is initialized with its size, as documented; no parent window.
    unsafe {
        let set = SetupDiCreateDeviceInfoList(None, None)?;
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut restart = BOOL(0);
        let r = SetupDiOpenDeviceInfoW(set, PCWSTR(w.as_ptr()), None, 0, Some(&mut data))
            .and_then(|()| DiUninstallDevice(HWND::default(), set, &data, 0, Some(&mut restart)));
        let _ = SetupDiDestroyDeviceInfoList(set);
        r?;
        Ok(if restart.as_bool() {
            Done::AfterRestart
        } else {
            Done::Now
        })
    }
}

/// The driver files (.inf) in `dir` and the folders in it that name one of these hardware
/// ids. (Reads files only.)
fn fitting(dir: &std::path::Path, ids: &[String], depth: u32, out: &mut Vec<std::path::PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for e in read.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth > 0 {
            fitting(&path, ids, depth - 1, out);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("inf"))
            && e.metadata().is_ok_and(|m| m.len() < 16 << 20)
            && let Ok(bytes) = std::fs::read(&path)
            && names_one(&bytes, ids)
        {
            out.push(path);
        }
    }
}

/// Whether the text of an .inf file, in either encoding, has one of these ids as a word.
fn names_one(bytes: &[u8], ids: &[String]) -> bool {
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let u: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            String::from_utf16_lossy(&u)
        }
        b => String::from_utf8_lossy(b).into_owned(),
    }
    .to_lowercase();
    let end = |c: char| !(c.is_ascii_alphanumeric() || "&_\\.-".contains(c));
    ids.iter().any(|id| {
        let id = id.to_lowercase();
        text.match_indices(&id)
            .any(|(i, _)| text[i + id.len()..].chars().next().is_none_or(end))
    })
}

/// Installs the driver in `dir` that is for this device. Administrators only; Windows checks
/// its signature, and may ask about its maker.
/// <https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-updatedriverforplugandplaydevicesw>
pub fn install_driver(id: &str, dir: &std::path::Path) -> Result<Done, String> {
    let d = details(id).map_err(|e| e.message())?;
    let ids: Vec<String> = d
        .hardware_ids
        .iter()
        .chain(&d.compatible_ids)
        .cloned()
        .collect();
    let mut infs = Vec::new();
    fitting(dir, &ids, 8, &mut infs);
    if infs.is_empty() {
        return Err("no driver in that folder is for this device".into());
    }
    let mut last = String::new();
    // The best fitting id first, as Windows lists them.
    for id in &ids {
        for inf in &infs {
            let (w, path) = (crate::wide(id), crate::wide(&inf.to_string_lossy()));
            let mut restart = BOOL(0);
            // SAFETY: NUL-terminated strings and an out-pointer that outlive the call; no
            // window.
            let r = unsafe {
                UpdateDriverForPlugAndPlayDevicesW(
                    None,
                    PCWSTR(w.as_ptr()),
                    PCWSTR(path.as_ptr()),
                    UPDATEDRIVERFORPLUGANDPLAYDEVICES_FLAGS(0),
                    Some(&mut restart),
                )
            };
            match r {
                Ok(()) => {
                    return Ok(if restart.as_bool() {
                        Done::AfterRestart
                    } else {
                        Done::Now
                    });
                }
                Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {
                    last = "the driver it has is newer, or fits better".into();
                }
                Err(e) if last.is_empty() => last = e.message(),
                Err(_) => {}
            }
        }
    }
    Err(last)
}

/// Goes back to the driver the device had before. Administrators only.
/// <https://learn.microsoft.com/en-us/windows/win32/api/newdev/nf-newdev-dirollbackdriver>
pub fn roll_back(id: &str) -> Result<Done, String> {
    let w = crate::wide(id);
    // SAFETY: as in `uninstall`.
    let r = unsafe {
        let set = SetupDiCreateDeviceInfoList(None, None).map_err(|e| e.message())?;
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut restart = BOOL(0);
        let r = SetupDiOpenDeviceInfoW(set, PCWSTR(w.as_ptr()), None, 0, Some(&mut data))
            .and_then(|()| {
                DiRollbackDriver(set, &data, None, ROLLBACK_FLAG_NO_UI, Some(&mut restart))
            })
            .map(|()| restart.as_bool());
        let _ = SetupDiDestroyDeviceInfoList(set);
        r
    };
    match r {
        Ok(true) => Ok(Done::AfterRestart),
        Ok(false) => Ok(Done::Now),
        Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {
            Err("Windows kept no earlier driver for it".into())
        }
        Err(e) => Err(e.message()),
    }
}

/// What a problem code means, and what helps: for people.
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/device-manager-error-messages>
pub fn problem_text(code: u32) -> (&'static str, &'static str) {
    match code {
        1 => (
            "Not set up yet",
            "Windows has no driver installed for it. Install the maker's driver.",
        ),
        3 | 18 | 28 => (
            "No working driver",
            "Its driver is missing or damaged. Install the maker's driver, or uninstall the device and scan again.",
        ),
        9 | 33 | 34 | 35 | 36 => (
            "The PC's firmware describes it wrongly",
            "Updating the motherboard's BIOS usually helps.",
        ),
        10 => (
            "Could not start",
            "Its driver reported an error. Unplug it and plug it in again, or install a newer driver.",
        ),
        12 => (
            "Not enough free resources",
            "Another device uses what it needs. Turn off one of the two, or change its slot.",
        ),
        14 => ("Needs a restart", "It works after Windows restarts."),
        16 | 17 => (
            "Windows could not tell what it needs",
            "Uninstall it and scan again.",
        ),
        19 => (
            "Its settings in the registry are damaged",
            "Uninstall it and scan again.",
        ),
        21 => ("Being removed", "Scan again, or restart the PC."),
        22 => ("Turned off", "It can be turned on again here."),
        24 => (
            "Not there, or not working",
            "Check that it is plugged in and has power.",
        ),
        29 => (
            "Turned off in the firmware",
            "Turn it on in the BIOS settings.",
        ),
        31 => (
            "Windows could not load its driver",
            "Install the maker's newest driver.",
        ),
        32 => (
            "Its driver's service is turned off",
            "Another driver may be doing its work.",
        ),
        37 | 39 | 40 => (
            "Its driver failed to load",
            "The driver is damaged or does not fit this Windows. Reinstall it.",
        ),
        38 => (
            "An older copy of its driver is still loaded",
            "Restart the PC.",
        ),
        41 => (
            "The driver found no hardware",
            "The device may be gone, or not be plug and play.",
        ),
        42 => ("A second copy of a device", "Restart the PC."),
        43 => (
            "It reported a fault and was stopped",
            "Unplug it and plug it in again. If that does not help, it may be broken.",
        ),
        44 => ("Stopped by an app or service", "Restart the PC."),
        45 => ("Not connected", "Connect it to use it."),
        46 => ("The PC is shutting down", "It works after the next start."),
        47 => (
            "Ready to be unplugged",
            "Unplug it and plug it in again to use it.",
        ),
        48 => (
            "Its driver is blocked",
            "Windows knows that it causes trouble. Get a newer one from the maker.",
        ),
        49 => (
            "The registry has no room for it",
            "Uninstall devices that are no longer used (Hidden devices).",
        ),
        50 => (
            "Windows could not apply its settings",
            "Uninstall it and scan again.",
        ),
        51 => (
            "Waiting for another device",
            "It starts when that one does.",
        ),
        52 => (
            "Its driver is not signed",
            "Windows does not load drivers it cannot verify. Get a signed one from the maker.",
        ),
        53 => (
            "Used by the Windows debugger",
            "Turn off kernel debugging to use it.",
        ),
        54 => (
            "Being reset",
            "It comes back by itself, or after a restart.",
        ),
        55 => ("Locked away by a kiosk setting", "Unlock the PC to use it."),
        56 => ("Being set up", "Windows is still configuring it."),
        57 => (
            "Given to a virtual machine",
            "It is not available to Windows while the machine has it.",
        ),
        _ => ("Has a problem", "Windows gives no description of it."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_split_at_nul() {
        let b: Vec<u8> = "one\0two\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(strings(&b), ["one", "two"]);
        assert!(strings(&[]).is_empty());
    }

    #[test]
    fn every_problem_has_words() {
        for code in 0..70 {
            let (what, help) = problem_text(code);
            assert!(!what.is_empty() && !help.is_empty());
        }
    }

    /// Reading changes nothing, and every PC has devices.
    #[test]
    fn lists_devices() {
        let all = list(false).unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().all(|d| d.state != State::Absent));
        details(&all[0].id).unwrap();
    }
}
