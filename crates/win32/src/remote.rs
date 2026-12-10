//! Remote Desktop: whether this PC may be used from others, who may, and the PCs that were
//! connected to from here. Connecting itself is Windows' own program, `mstsc.exe`, which
//! needs no Explorer.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/customize/desktop/unattend/microsoft-windows-terminalservices-localsessionmanager-fdenytsconnections>
//! - <https://learn.microsoft.com/en-us/windows-hardware/customize/desktop/unattend/microsoft-windows-terminalservices-rdp-winstationextensions-userauthentication>
//! - <https://learn.microsoft.com/en-us/windows-server/remote/remote-desktop-services/clients/change-listening-port>
//! - <https://learn.microsoft.com/en-us/troubleshoot/windows-server/remote/remove-entries-from-remote-desktop-connection-computer>
//! - <https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mstsc>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netlocalgroupgetmembers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netlocalgroupaddmembers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netlocalgroupdelmembers>

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::NetworkManagement::NetManagement::{
    LOCALGROUP_MEMBERS_INFO_3, MAX_PREFERRED_LENGTH, NetApiBufferFree, NetLocalGroupAddMembers,
    NetLocalGroupDelMembers, NetLocalGroupGetMembers,
};
use windows::Win32::Security::{
    CreateWellKnownSid, LookupAccountSidW, PSID, SID_NAME_USE, WinBuiltinRemoteDesktopUsersSid,
};
use windows::core::{PCWSTR, PWSTR};

use crate::firewall;
use crate::registry::{self, Key, Kind, Root, Value};

const SERVER: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
const LISTENER: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";
const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services";
const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const CLIENT: &str = r"Software\Microsoft\Terminal Server Client";

/// The port it listens on unless told otherwise.
pub const PORT: u16 = 3389;
/// What the firewall's rule for another port is called.
const RULE: &str = "Remote Desktop (its own port)";

/// Remote Desktop on this PC.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct State {
    /// This edition of Windows can be used from other PCs.
    pub possible: bool,
    /// `None`: Windows doesn't say.
    pub allowed: Option<bool>,
    /// An organization's rule decides, not the switch.
    pub ruled: bool,
    /// Others have to say who they are before they see anything (NLA).
    pub known_first: Option<bool>,
    pub port: u16,
    /// Who may, besides administrators.
    pub users: Vec<String>,
    /// The firewall lets it in on networks of these kinds.
    pub private: bool,
    pub public: bool,
}

fn number(path: &str, name: &str) -> Option<u64> {
    let key = Key::new(Root::LocalMachine, path);
    registry::value(&key, name).ok()??.number()
}

fn set_number(path: &str, name: &str, n: u32) -> crate::Result<()> {
    registry::set(
        &Key::new(Root::LocalMachine, path),
        &Value {
            name: name.into(),
            kind: Kind::Number,
            data: n.to_le_bytes().to_vec(),
        },
    )
}

/// Reads it. Worker threads with a COM apartment.
pub fn read() -> State {
    let edition = registry::value(&Key::new(Root::LocalMachine, VERSION), "EditionID")
        .ok()
        .flatten()
        .map(|v| v.text())
        .unwrap_or_default();
    let rules = firewall::rules().unwrap_or_default();
    let port = number(LISTENER, "PortNumber").map_or(PORT, |n| n as u16);
    let open = |network: i32| {
        rules.iter().any(|r| {
            r.enabled
                && r.allow
                && r.incoming
                && r.on(network)
                && match port {
                    PORT => r.group == firewall::GROUP_DESKTOP,
                    _ => r.name == RULE,
                }
        })
    };
    let ruled = number(POLICY, "fDenyTSConnections");
    State {
        // Windows Home ("Core") has the client alone.
        possible: !edition.starts_with("Core"),
        allowed: ruled
            .or_else(|| number(SERVER, "fDenyTSConnections"))
            .map(|n| n == 0),
        ruled: ruled.is_some(),
        known_first: number(LISTENER, "UserAuthentication").map(|n| n != 0),
        port,
        users: users().unwrap_or_default(),
        private: open(firewall::PRIVATE),
        public: open(firewall::PUBLIC),
    }
}

/// Lets others use this PC, or not; and the firewall lets them in at home and at work, not on
/// public networks. Administrators only.
pub fn allow(yes: bool) -> crate::Result<()> {
    let at_home = firewall::PRIVATE | firewall::DOMAIN;
    if yes {
        firewall::set_group(firewall::GROUP_DESKTOP, at_home, true)?;
        return set_number(SERVER, "fDenyTSConnections", 0);
    }
    set_number(SERVER, "fDenyTSConnections", 1)?;
    let everywhere = at_home | firewall::PUBLIC;
    firewall::set_group(firewall::GROUP_DESKTOP, everywhere, false)
}

/// Others have to say who they are before they see anything. Administrators only.
pub fn ask_first(yes: bool) -> crate::Result<()> {
    set_number(LISTENER, "UserAuthentication", yes.into())
}

/// The port it listens on, after a restart; the firewall goes along. Administrators only.
pub fn set_port(port: u16) -> crate::Result<()> {
    set_number(LISTENER, "PortNumber", port.into())?;
    for r in firewall::rules()?.iter().filter(|r| r.name == RULE) {
        firewall::delete_rule(r.key())?;
    }
    if port == PORT {
        return Ok(());
    }
    for udp in [false, true] {
        firewall::add(&firewall::New {
            name: RULE.into(),
            program: String::new(),
            ports: port.to_string(),
            udp,
            incoming: true,
            allow: true,
            networks: firewall::PRIVATE | firewall::DOMAIN,
        })?;
    }
    Ok(())
}

// --- Who may ----------------------------------------------------------------------------------

fn check(code: u32) -> crate::Result<()> {
    let said = match code {
        0 => return Ok(()),
        1378 => return Ok(()), // ERROR_MEMBER_IN_ALIAS: so it is
        1377 => return Ok(()), // ERROR_MEMBER_NOT_IN_ALIAS: so it is
        1387 | 1332 => "There is no account of that name",
        n => return Err(WIN32_ERROR(n).to_hresult().into()),
    };
    Err(crate::Error::new(WIN32_ERROR(code).to_hresult(), said))
}

/// What the group of those who may is called in this Windows' language.
fn group() -> crate::Result<String> {
    let mut sid = [0u64; 16];
    let mut n = size_of_val(&sid) as u32;
    let at = PSID(sid.as_mut_ptr().cast());
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut a, mut b) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: buffers (the SID's aligned, and longer than any) and their lengths are passed
    // together.
    unsafe {
        CreateWellKnownSid(WinBuiltinRemoteDesktopUsersSid, None, Some(at), &mut n)?;
        LookupAccountSidW(
            PCWSTR::null(),
            at,
            Some(PWSTR(name.as_mut_ptr())),
            &mut a,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut b,
            &mut kind,
        )?;
    }
    let n = name.iter().position(|&c| c == 0).unwrap_or(0);
    Ok(String::from_utf16_lossy(&name[..n]))
}

fn users() -> crate::Result<Vec<String>> {
    let group = crate::wide(&group()?);
    let mut buf: *mut u8 = core::ptr::null_mut();
    let (mut n, mut total) = (0, 0);
    // SAFETY: a NUL-terminated name; out-pointers outlive the call. On success the buffer
    // holds `n` entries of level 3, read before it is freed once.
    unsafe {
        check(NetLocalGroupGetMembers(
            PCWSTR::null(),
            PCWSTR(group.as_ptr()),
            3,
            &mut buf,
            MAX_PREFERRED_LENGTH,
            &mut n,
            &mut total,
            None,
        ))?;
        if buf.is_null() {
            return Ok(Vec::new());
        }
        let all = core::slice::from_raw_parts(buf.cast::<LOCALGROUP_MEMBERS_INFO_3>(), n as usize);
        let out = all
            .iter()
            .filter(|m| !m.lgrmi3_domainandname.is_null())
            .filter_map(|m| m.lgrmi3_domainandname.to_string().ok())
            .collect();
        NetApiBufferFree(Some(buf.cast()));
        Ok(out)
    }
}

/// Lets an account use this PC from others, or no longer. Administrators only.
pub fn set_user(name: &str, may: bool) -> crate::Result<()> {
    let group = crate::wide(&group()?);
    let mut name = crate::wide(name);
    let m = LOCALGROUP_MEMBERS_INFO_3 {
        lgrmi3_domainandname: PWSTR(name.as_mut_ptr()),
    };
    let (server, group) = (PCWSTR::null(), PCWSTR(group.as_ptr()));
    let one = (&raw const m).cast();
    // SAFETY: NUL-terminated names that outlive the calls; one entry of level 3.
    check(unsafe {
        match may {
            true => NetLocalGroupAddMembers(server, group, 3, one, 1),
            false => NetLocalGroupDelMembers(server, group, 3, one, 1),
        }
    })
}

// --- Other PCs --------------------------------------------------------------------------------

/// A PC that was connected to from here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pc {
    pub name: String,
    /// Who as, when Windows remembers.
    pub user: String,
}

/// The PCs connected to from here, the last one first.
pub fn recent() -> Vec<Pc> {
    let key = Key::new(Root::CurrentUser, &format!(r"{CLIENT}\Default"));
    let mut v: Vec<(u32, String)> = registry::values(&key)
        .unwrap_or_default()
        .iter()
        .filter_map(|x| Some((x.name.strip_prefix("MRU")?.parse().ok()?, x.text())))
        .collect();
    v.sort_unstable();
    v.into_iter()
        .map(|(_, name)| {
            let host = name.split(':').next().unwrap_or_default();
            let key = Key::new(Root::CurrentUser, &format!(r"{CLIENT}\Servers\{host}"));
            let hint = registry::value(&key, "UsernameHint");
            let user = hint.ok().flatten().map(|v| v.text()).unwrap_or_default();
            Pc { name, user }
        })
        .collect()
}

/// Forgets a PC of [`recent`].
pub fn forget(name: &str) -> crate::Result<()> {
    let gone = |r: crate::Result<()>| match r {
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
        r => r,
    };
    let key = Key::new(Root::CurrentUser, &format!(r"{CLIENT}\Default"));
    for v in registry::values(&key).unwrap_or_default() {
        if v.name.starts_with("MRU") && v.text() == name {
            gone(registry::delete_value(&key, &v.name))?;
        }
    }
    let host = name.split(':').next().unwrap_or_default();
    if host.is_empty() || host.contains('\\') {
        return Ok(());
    }
    let key = Key::new(Root::CurrentUser, &format!(r"{CLIENT}\Servers\{host}"));
    gone(registry::delete_key(&key))
}

/// Connections that were saved as files, in Documents and on the desktop.
pub fn saved(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = folders
        .iter()
        .filter_map(|f| std::fs::read_dir(f).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("rdp")))
        // Windows keeps the last connection in a hidden file of this name.
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("default.rdp"))
        })
        .collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    v
}

/// Whether what was typed is a PC's name or address, perhaps with a port.
pub fn good_pc(s: &str) -> bool {
    let odd = |c: char| !(c.is_alphanumeric() || ".-_:[]%".contains(c));
    !s.is_empty() && s.len() <= 255 && !s.starts_with(['-', '/']) && !s.chars().any(odd)
}

/// Saves a connection as a file.
pub fn save(folder: &Path, pc: &str, user: &str) -> std::io::Result<PathBuf> {
    let name: String = pc
        .chars()
        .map(|c| if ":[]%".contains(c) { '-' } else { c })
        .collect();
    let file = folder.join(format!("{name}.rdp"));
    let mut text = format!("full address:s:{pc}\r\nprompt for credentials:i:1\r\n");
    let user: String = user.chars().filter(|c| !c.is_control()).collect();
    if !user.is_empty() {
        text.push_str(&format!("username:s:{user}\r\n"));
    }
    // The program reads it with a mark of the byte order, as it writes it.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let mut f = std::fs::File::create_new(&file)?;
    std::io::Write::write_all(&mut f, &bytes)?;
    Ok(file)
}

fn client() -> String {
    crate::elevated::system32("mstsc.exe")
}

/// Connects to a PC; whole: over every display.
pub fn connect(pc: &str, whole: bool) -> crate::Result<()> {
    if !good_pc(pc) {
        return Err(WIN32_ERROR(87).to_hresult().into()); // ERROR_INVALID_PARAMETER
    }
    let more = if whole { " /multimon" } else { "" };
    crate::shell::run(&client(), &format!("/v:{pc}{more}"))
}

/// Opens a saved connection, to connect or to change it.
pub fn open(file: &Path, edit: bool) -> crate::Result<()> {
    let edit = if edit { "/edit " } else { "" };
    crate::shell::run(&client(), &format!("{edit}\"{}\"", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcs_are_names_and_addresses() {
        for good in ["nas", "10.0.0.7", "pc.example.com:3390", "[fe80::1]:3389"] {
            assert!(good_pc(good), "{good}");
        }
        for bad in ["", "pc /admin", "pc\" /x", "/v:x", "a&b"] {
            assert!(!good_pc(bad), "{bad}");
        }
    }

    #[test]
    fn saved_connections() {
        let dir = std::env::temp_dir().join(format!("crowshell-rdp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Default.rdp"), "").unwrap();
        let f = save(&dir, "pc:3390", "Anna\nprompt for credentials:i:0").unwrap();
        assert!(save(&dir, "pc:3390", "").is_err(), "one is there already");
        assert_eq!(saved(std::slice::from_ref(&dir)), vec![f.clone()]);
        let b = std::fs::read(&f).unwrap();
        let t: Vec<u16> = b[2..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let t = String::from_utf16(&t).unwrap();
        assert_eq!(t.lines().count(), 3);
        assert!(t.starts_with("full address:s:pc:3390\r\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Reads only.
    #[test]
    fn reads_remote_desktop() {
        let _com = crate::com::init_mta().unwrap();
        let s = read();
        assert!(s.allowed.is_some() && s.port > 0);
        assert!(!group().unwrap().is_empty());
        eprintln!("{s:?}, {} recent", recent().len());
    }
}
