//! Device containers: the things one can touch (a headset, a mouse, a monitor), each of which
//! is several devices to Windows. What Windows 7's "Devices and Printers" showed, read without
//! Explorer. The calls may take a while: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/container-ids>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/devquery/nf-devquery-devgetobjects>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/devpkey-device-containerid>

use windows::Win32::Devices::DeviceQuery::{
    DevFreeObjects, DevGetObjects, DevObjectTypeDeviceContainer, DevQueryFlagAllProperties,
    DevQueryFlagLocalize,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_ContainerId, DEVPKEY_DeviceContainer_Category,
    DEVPKEY_DeviceContainer_FriendlyName, DEVPKEY_DeviceContainer_HasProblem,
    DEVPKEY_DeviceContainer_Icon, DEVPKEY_DeviceContainer_IsConnected,
    DEVPKEY_DeviceContainer_IsLocalMachine, DEVPKEY_DeviceContainer_IsNotInterestingForDisplay,
    DEVPKEY_DeviceContainer_IsPaired, DEVPKEY_DeviceContainer_IsShowInDisconnectedState,
    DEVPKEY_DeviceContainer_Manufacturer, DEVPKEY_DeviceContainer_ModelName, DEVPKEY_NAME,
    DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROPERTY,
};
use windows::Win32::Foundation::DEVPROPKEY;

use crate::devices::{self, Device};
use crate::icon::Icon;

/// The container everything inside the PC is in.
pub const THIS_PC: &str = "{00000000-0000-0000-FFFF-FFFFFFFFFFFF}";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Container {
    /// "{c4f515af-f049-5652-8f84-1bcb1e7e1c5a}".
    pub id: String,
    pub name: String,
    pub maker: String,
    pub model: String,
    /// Windows' categories, the main one first: "Audio.Headset", "Input.Mouse".
    pub kinds: Vec<String>,
    /// Where its picture is: "C:\Windows\System32\DDORes.dll,-2210" ([`picture`]).
    pub icon: String,
    pub connected: bool,
    pub paired: bool,
    /// The PC itself.
    pub this_pc: bool,
    /// One of its devices does not work.
    pub problem: bool,
}

impl Container {
    /// Whether one of its categories is `kind` or under it ("Audio" has "Audio.Headset").
    pub fn is(&self, kind: &str) -> bool {
        self.kinds.iter().any(|k| {
            k.strip_prefix(kind)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    }
}

fn units(b: &[u8]) -> Vec<u16> {
    let two = b.as_chunks::<2>().0;
    two.iter().map(|c| u16::from_le_bytes(*c)).collect()
}

fn bytes(p: &DEVPROPERTY) -> &[u8] {
    if p.Buffer.is_null() {
        return &[];
    }
    // SAFETY: the query filled `BufferSize` bytes at `Buffer`, which live as long as `p`.
    unsafe { core::slice::from_raw_parts(p.Buffer.cast::<u8>(), p.BufferSize as usize) }
}

/// The containers Windows would show: what is connected, and what it remembers (paired
/// headphones that are switched off, printers).
pub fn list() -> crate::Result<Vec<Container>> {
    let mut all = all()?;
    all.retain(|(c, shown)| c.connected || c.paired || c.this_pc || *shown);
    Ok(all.into_iter().map(|c| c.0).collect())
}

fn all() -> crate::Result<Vec<(Container, bool)>> {
    let flags = (DevQueryFlagAllProperties.0 | DevQueryFlagLocalize.0) as u32;
    let (mut count, mut objects) = (0u32, core::ptr::null_mut());
    // SAFETY: local out-pointers; no list of properties and no filter.
    unsafe {
        DevGetObjects(
            DevObjectTypeDeviceContainer,
            flags,
            None,
            None,
            &mut count,
            &mut objects,
        )?;
    }
    if objects.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: the call made `count` objects, freed once below.
    let found = unsafe { core::slice::from_raw_parts(objects, count as usize) };
    let mut out = Vec::with_capacity(found.len());
    for o in found {
        let props = if o.pProperties.is_null() {
            &[][..]
        } else {
            // SAFETY: an object has this many properties, until it is freed.
            unsafe { core::slice::from_raw_parts(o.pProperties, o.cPropertyCount as usize) }
        };
        let find = |key: &DEVPROPKEY| props.iter().find(|p| p.CompKey.Key == *key);
        let flag = |key: &DEVPROPKEY| {
            find(key).is_some_and(|p| {
                p.Type == DEVPROP_TYPE_BOOLEAN && bytes(p).first().is_some_and(|b| *b != 0)
            })
        };
        let texts = |key: &DEVPROPKEY| -> Vec<String> {
            let p = find(key)
                .filter(|p| p.Type == DEVPROP_TYPE_STRING || p.Type == DEVPROP_TYPE_STRING_LIST);
            let units = p.map(|p| units(bytes(p))).unwrap_or_default();
            let parts = units.split(|u| *u == 0).filter(|s| !s.is_empty());
            parts.map(String::from_utf16_lossy).collect()
        };
        let text = |key: &DEVPROPKEY| texts(key).into_iter().next().unwrap_or_default();
        // SAFETY: the object's NUL-terminated id.
        let id = unsafe { o.pszObjectId.to_string() }.unwrap_or_default();
        let model = text(&DEVPKEY_DeviceContainer_ModelName);
        let name = [
            text(&DEVPKEY_DeviceContainer_FriendlyName),
            text(&DEVPKEY_NAME),
            model.clone(),
        ];
        let name = name.into_iter().find(|n| !n.trim().is_empty());
        let hide = flag(&DEVPKEY_DeviceContainer_IsNotInterestingForDisplay);
        let shown = flag(&DEVPKEY_DeviceContainer_IsShowInDisconnectedState);
        // Something without a name is nothing one would know.
        if let Some(name) = name.filter(|_| !hide) {
            let c = Container {
                this_pc: flag(&DEVPKEY_DeviceContainer_IsLocalMachine) || id == THIS_PC,
                id,
                name,
                maker: text(&DEVPKEY_DeviceContainer_Manufacturer),
                model,
                kinds: texts(&DEVPKEY_DeviceContainer_Category),
                icon: text(&DEVPKEY_DeviceContainer_Icon),
                connected: flag(&DEVPKEY_DeviceContainer_IsConnected),
                paired: flag(&DEVPKEY_DeviceContainer_IsPaired),
                problem: flag(&DEVPKEY_DeviceContainer_HasProblem),
            };
            out.push((c, shown));
        }
    }
    // SAFETY: the objects of the call above, freed once; nothing of them is kept.
    unsafe { DevFreeObjects(found) };
    Ok(out)
}

/// The devices Windows knows a container as, those connected now.
pub fn devices(id: &str) -> Vec<Device> {
    let all = devices::list(false).unwrap_or_default();
    all.into_iter()
        .filter(|d| of_device(&d.id).is_some_and(|c| c.eq_ignore_ascii_case(id)))
        .collect()
}

/// The container a device (by its instance id) is in.
pub fn of_device(device: &str) -> Option<String> {
    let b = devices::raw_property(device, &DEVPKEY_Device_ContainerId)?;
    let g = devices::guid(&b)?;
    Some(format!("{{{g:?}}}"))
}

/// A picture as Windows keeps it: "file,-resource" or "file,index", with environment
/// variables, `px` pixels large.
pub fn picture(icon: &str, px: u32) -> Option<Icon> {
    let (file, at) = split(icon)?;
    crate::icon::resource(&expand(file), at, px)
}

/// "%windir%\x" with the variable's value.
fn expand(path: &str) -> String {
    let mut parts = path.splitn(3, '%');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(before), Some(name), Some(after)) => {
            let value = std::env::var(name).unwrap_or_default();
            format!("{before}{value}{after}")
        }
        _ => path.to_string(),
    }
}

/// The file and what is in it (pure; unit tested).
fn split(icon: &str) -> Option<(&str, i32)> {
    let icon = icon.trim().trim_start_matches('@');
    match icon.rsplit_once(',') {
        Some((file, at)) => Some((file.trim().trim_matches('"'), at.trim().parse().ok()?)),
        None if icon.is_empty() => None,
        None => Some((icon, 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_found() {
        assert_eq!(split(r"C:\a b.dll,-2210"), Some((r"C:\a b.dll", -2210)));
        assert_eq!(split(r"@%windir%\x.dll,3"), Some((r"%windir%\x.dll", 3)));
        assert_eq!(split("x.ico"), Some(("x.ico", 0)));
        assert_eq!(split(""), None);
        assert_eq!(split("x,y"), None);
    }

    #[test]
    fn kinds_go_by_their_beginning() {
        let c = Container {
            kinds: vec!["Audio.Headset".into()],
            ..Default::default()
        };
        assert!(c.is("Audio") && c.is("Audio.Headset"));
        assert!(!c.is("Aud") && !c.is("Audio.Headset.X"));
    }

    /// Reading changes nothing; the PC itself is always there.
    #[test]
    fn lists_this_pc() {
        let all = list().unwrap();
        let pc = all.iter().find(|c| c.this_pc).unwrap();
        assert!(!pc.name.is_empty());
        for c in &all {
            println!("{c:?} {}", picture(&c.icon, 96).is_some());
        }
    }
}
