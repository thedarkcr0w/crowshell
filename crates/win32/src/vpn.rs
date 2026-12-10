//! VPN connections: the user's phone book (Remote Access Service), connecting and
//! disconnecting; and the proxy programs use (WinINet). Connecting blocks: worker threads
//! only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rasenumentriesw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rasenumconnectionsw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rasdialw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rassetcredentialsw>
//! - <https://learn.microsoft.com/en-us/powershell/module/vpnclient/add-vpnconnection>
//! - <https://learn.microsoft.com/en-us/windows/win32/wininet/setting-and-retrieving-internet-options>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wininet/ns-wininet-internet_per_conn_optionw>

use windows::Win32::NetworkManagement::Rras::{
    ET_Optional, HRASCONN, RASCM_Password, RASCM_UserName, RASCONNW, RASCREDENTIALSW,
    RASDIALPARAMSW, RASENTRYNAMEW, RASENTRYW, RASEO_PreviewUserPw, RASEO_RemoteDefaultGateway,
    RASEO2_DontUseRasCredentials, RASEO2_Internet, RASEO2_SecureFileAndPrint, RASET_Broadband,
    RASFP_Ppp, RASNP_Ip, RASNP_Ipv6, RasDeleteEntryW, RasDialW, RasEnumConnectionsW,
    RasEnumEntriesW, RasGetEntryDialParamsW, RasGetErrorStringW, RasHangUpW, RasSetCredentialsW,
    RasSetEntryPropertiesW, RasValidateEntryNameW,
};
use windows::Win32::Networking::WinInet::{
    COOKIE_CACHE_ENTRY, DeleteUrlCacheEntryW, FindCloseUrlCache, FindFirstUrlCacheEntryW,
    FindNextUrlCacheEntryW, INTERNET_CACHE_ENTRY_INFOW, INTERNET_OPTION_PER_CONNECTION_OPTION,
    INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_PER_CONN_AUTOCONFIG_URL,
    INTERNET_PER_CONN_FLAGS, INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_OPTIONW,
    INTERNET_PER_CONN_OPTIONW_0, INTERNET_PER_CONN_PROXY_BYPASS, INTERNET_PER_CONN_PROXY_SERVER,
    InternetQueryOptionW, InternetSetOptionW, PROXY_TYPE_AUTO_DETECT, PROXY_TYPE_AUTO_PROXY_URL,
    PROXY_TYPE_DIRECT, PROXY_TYPE_PROXY, URLHISTORY_CACHE_ENTRY,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vpn {
    pub name: String,
    pub connected: bool,
}

/// Why something did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Windows has to ask the user something: [`dialog`] does.
    Asks,
    Said(String),
}

const ERROR_BUFFER_TOO_SMALL: u32 = 603;
/// The connection needs the user.
const ERROR_INTERACTIVE_MODE: u32 = 703;

fn said(code: u32) -> Result<(), Failure> {
    match code {
        0 => Ok(()),
        ERROR_INTERACTIVE_MODE => Err(Failure::Asks),
        n => {
            let mut buf = [0u16; 512];
            // SAFETY: the buffer's length travels with it.
            let text = match unsafe { RasGetErrorStringW(n, &mut buf) } {
                0 => until_nul(&buf).trim().to_string(),
                _ => windows::Win32::Foundation::WIN32_ERROR(n)
                    .to_hresult()
                    .message(),
            };
            Err(Failure::Said(text))
        }
    }
}

fn until_nul(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

/// Copies `s` into a fixed buffer, NUL-terminated (cut short when it is too long).
fn fill<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (o, c) in out[..N - 1].iter_mut().zip(s.encode_utf16()) {
        *o = c;
    }
    out
}

/// The connections that are up: their names and handles.
fn connections() -> Vec<(String, HRASCONN)> {
    let size = size_of::<RASCONNW>();
    let mut v = vec![RASCONNW::default(); 1];
    loop {
        v[0].dwSize = size as u32;
        let (mut bytes, mut n) = ((size * v.len()) as u32, 0u32);
        // SAFETY: the array is `bytes` long and says the size of its first element.
        match unsafe { RasEnumConnectionsW(Some(v.as_mut_ptr()), &mut bytes, &mut n) } {
            0 => {
                v.truncate(n as usize);
                break;
            }
            ERROR_BUFFER_TOO_SMALL if bytes as usize > size * v.len() => {
                v.resize((bytes as usize).div_ceil(size), RASCONNW::default());
            }
            _ => return Vec::new(),
        }
    }
    v.iter()
        .map(|c| {
            let (name, handle) = (c.szEntryName, c.hrasconn); // packed: copied out
            (until_nul(&name), handle)
        })
        .collect()
}

/// The user's VPN connections, by name.
pub fn list() -> Vec<Vpn> {
    let size = size_of::<RASENTRYNAMEW>();
    let mut v = vec![RASENTRYNAMEW::default(); 1];
    loop {
        v[0].dwSize = size as u32;
        let (mut bytes, mut n) = ((size * v.len()) as u32, 0u32);
        let null = PCWSTR::null();
        // SAFETY: as in `connections`; no phone book is all of them.
        match unsafe { RasEnumEntriesW(null, null, Some(v.as_mut_ptr()), &mut bytes, &mut n) } {
            0 => {
                v.truncate(n as usize);
                break;
            }
            ERROR_BUFFER_TOO_SMALL if bytes as usize > size * v.len() => {
                v.resize((bytes as usize).div_ceil(size), RASENTRYNAMEW::default());
            }
            _ => return Vec::new(),
        }
    }
    let up = connections();
    let mut out: Vec<Vpn> = v
        .iter()
        .map(|e| {
            let name = until_nul(&e.szEntryName);
            Vpn {
                connected: up.iter().any(|u| u.0 == name),
                name,
            }
        })
        .collect();
    out.sort_by_key(|v| v.name.to_lowercase());
    out.dedup();
    out
}

/// Connects with the name and password Windows remembers.
pub fn connect(name: &str) -> Result<(), Failure> {
    let mut p = RASDIALPARAMSW {
        dwSize: size_of::<RASDIALPARAMSW>() as u32,
        szEntryName: fill(name),
        ..Default::default()
    };
    let mut password = BOOL(0);
    let mut handle = HRASCONN::default();
    // SAFETY: the structure says its size; out-pointers are locals. Without a notifier the
    // call returns when it is connected or not.
    unsafe {
        said(RasGetEntryDialParamsW(
            PCWSTR::null(),
            &mut p,
            &mut password,
        ))?;
        let r = RasDialW(None, PCWSTR::null(), &p, 0, None, &mut handle);
        if r != 0 && !handle.0.is_null() {
            // A connection that failed has to be hung up all the same.
            RasHangUpW(handle);
        }
        said(r)
    }
}

pub fn disconnect(name: &str) -> Result<(), Failure> {
    for (n, h) in connections() {
        if n == name {
            // SAFETY: a handle Windows just gave.
            said(unsafe { RasHangUpW(h) })?;
        }
    }
    Ok(())
}

pub fn remove(name: &str) -> Result<(), Failure> {
    let w = crate::wide(name);
    // SAFETY: a NUL-terminated name in the user's phone book.
    said(unsafe { RasDeleteEntryW(PCWSTR::null(), PCWSTR(w.as_ptr())) })
}

/// Remembers the name and password of a connection.
pub fn set_credentials(name: &str, user: &str, password: &str) -> Result<(), Failure> {
    let w = crate::wide(name);
    let c = RASCREDENTIALSW {
        dwSize: size_of::<RASCREDENTIALSW>() as u32,
        dwMask: RASCM_UserName | RASCM_Password,
        szUserName: fill(user),
        szPassword: fill(password),
        ..Default::default()
    };
    // SAFETY: a NUL-terminated name; the structure says its size.
    said(unsafe { RasSetCredentialsW(PCWSTR::null(), PCWSTR(w.as_ptr()), &c, false) })
}

/// Windows' own window for a connection, which asks for what is missing (or, to `edit` it,
/// shows how it is set up). It needs no Explorer.
pub fn dialog(name: &str, edit: bool) -> crate::Result<()> {
    let name = name.replace('"', "");
    let what = if edit { "-e" } else { "-d" };
    crate::shell::run("rasphone.exe", &format!("{what} \"{name}\""))
}

/// The kinds of tunnel a connection can have, as `Add-VpnConnection` names them.
pub const TUNNELS: [&str; 5] = ["Automatic", "Ikev2", "Sstp", "L2tp", "Pptp"];

/// Where the command finds the shared key: the command itself is written down by Windows (event
/// logs), and shown by every list of programs.
const KEY: &str = "CROWSHELL_VPN_KEY";

/// The command that adds a connection (pure; unit tested).
fn add_command(name: &str, server: &str, tunnel: &str, key: &str) -> String {
    // PowerShell takes typographic quotes for quotes too: each is doubled to mean itself.
    let q = |s: &str| {
        let mut out = String::from("'");
        for c in s.chars() {
            out.push(c);
            if matches!(c, '\'' | '\u{2018}'..='\u{201B}') {
                out.push(c);
            }
        }
        out.push('\'');
        out
    };
    let mut c = format!(
        "$ErrorActionPreference='Stop'; Add-VpnConnection -Name {} -ServerAddress {} \
         -TunnelType {tunnel} -RememberCredential -Force",
        q(name),
        q(server)
    );
    if tunnel == "L2tp" && !key.is_empty() {
        c.push_str(&format!(" -L2tpPsk $env:{KEY}"));
    }
    c
}

/// Adds a connection. `key` is the shared key of an L2TP one. Takes seconds.
pub fn add(
    name: &str,
    server: &str,
    tunnel: usize,
    key: &str,
    user: &str,
    password: &str,
) -> Result<(), Failure> {
    let odd = |s: &str| s.is_empty() || s.chars().any(|c| c.is_control() || c == '"');
    if odd(name) || odd(server) || key.contains('"') {
        return Err(Failure::Said("It needs a name and a server".into()));
    }
    let tunnel = TUNNELS.get(tunnel).copied().unwrap_or(TUNNELS[0]);
    let command = add_command(name, server, tunnel, key);
    let args = format!("-NoProfile -NonInteractive -Command \"{command}\"");
    let shell = crate::elevated::system32(r"WindowsPowerShell\v1.0\powershell.exe");
    match crate::elevated::quietly_with(&shell, &args, &[(KEY, key)]) {
        Ok(0) => {}
        Ok(_) => {
            let m = "Windows didn't take it: is there one of that name already?";
            return Err(Failure::Said(m.into()));
        }
        Err(e) => return Err(Failure::Said(e.message())),
    }
    match user {
        "" => Ok(()),
        u => set_credentials(name, u, password),
    }
}

/// Adds a connection that a cable or DSL modem makes with a name and a password (PPPoE).
/// <https://learn.microsoft.com/en-us/windows/win32/api/ras/nf-ras-rassetentrypropertiesw>
pub fn add_broadband(name: &str, user: &str, password: &str) -> Result<(), Failure> {
    let w = crate::wide(name);
    // SAFETY: a NUL-terminated name.
    match unsafe { RasValidateEntryNameW(PCWSTR::null(), PCWSTR(w.as_ptr())) } {
        0 | 621 | 623 => {} // no phone book yet
        183 => return Err(Failure::Said("There is one of that name already".into())),
        _ => return Err(Failure::Said("It can't have that name".into())),
    }
    let e = RASENTRYW {
        dwSize: size_of::<RASENTRYW>() as u32,
        dwfOptions: RASEO_RemoteDefaultGateway | RASEO_PreviewUserPw,
        dwfOptions2: RASEO2_Internet | RASEO2_DontUseRasCredentials | RASEO2_SecureFileAndPrint,
        dwfNetProtocols: RASNP_Ip | RASNP_Ipv6,
        dwFramingProtocol: RASFP_Ppp,
        szDeviceType: fill("PPPoE"), // RASDT_PPPoE
        szDeviceName: fill("WAN Miniport (PPPOE)"),
        dwType: RASET_Broadband,
        dwEncryptionType: ET_Optional,
        ..Default::default()
    };
    // SAFETY: a NUL-terminated name; the structure says its size, and no device data goes
    // with it.
    said(unsafe {
        RasSetEntryPropertiesW(
            PCWSTR::null(),
            PCWSTR(w.as_ptr()),
            &e,
            size_of::<RASENTRYW>() as u32,
            None,
            0,
        )
    })?;
    match user {
        "" => Ok(()),
        u => set_credentials(name, u, password),
    }
}

/// How programs that use Windows' settings get to the internet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proxy {
    pub on: bool,
    /// "host:port".
    pub server: String,
    /// Where they go without it: "*.example.com;<local>".
    pub except: String,
    /// The network is asked for a script that says it.
    pub detect: bool,
    /// The script at this address says it.
    pub by_script: bool,
    pub script: String,
}

/// What is not for the proxy, as Windows wants it, from what was typed: names with spaces,
/// commas or semicolons between them. `local`: nothing without a dot in its name either.
pub fn exceptions(typed: &str, local: bool) -> String {
    let mut v: Vec<&str> = typed
        .split([' ', ',', ';'])
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("<local>"))
        .collect();
    if local {
        v.push("<local>");
    }
    v.join(";")
}

fn option(id: windows::Win32::Networking::WinInet::INTERNET_PER_CONN) -> INTERNET_PER_CONN_OPTIONW {
    INTERNET_PER_CONN_OPTIONW {
        dwOption: id,
        Value: INTERNET_PER_CONN_OPTIONW_0::default(),
    }
}

/// Everything a [`Proxy`] says.
fn all_options() -> [INTERNET_PER_CONN_OPTIONW; 4] {
    [
        option(INTERNET_PER_CONN_FLAGS),
        option(INTERNET_PER_CONN_PROXY_SERVER),
        option(INTERNET_PER_CONN_PROXY_BYPASS),
        option(INTERNET_PER_CONN_AUTOCONFIG_URL),
    ]
}

fn options(list: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: PWSTR::null(), // the network rather than a dial-up connection
        dwOptionCount: list.len() as u32,
        dwOptionError: 0,
        pOptions: list.as_mut_ptr(),
    }
}

pub fn proxy() -> crate::Result<Proxy> {
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
    let mut o = all_options();
    let mut list = options(&mut o);
    let mut size = list.dwSize;
    // SAFETY: the list and its options outlive the call; the strings it gives are read and
    // freed once, as documented.
    unsafe {
        InternetQueryOptionW(
            None,
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            Some((&mut list as *mut INTERNET_PER_CONN_OPTION_LISTW).cast()),
            &mut size,
        )?;
        let text = |p: PWSTR| {
            if p.is_null() {
                return String::new();
            }
            let s = p.to_string().unwrap_or_default();
            let _ = GlobalFree(Some(HGLOBAL(p.0.cast())));
            s
        };
        let flags = o[0].Value.dwValue;
        Ok(Proxy {
            on: flags & PROXY_TYPE_PROXY != 0,
            detect: flags & PROXY_TYPE_AUTO_DETECT != 0,
            by_script: flags & PROXY_TYPE_AUTO_PROXY_URL != 0,
            server: text(o[1].Value.pszValue),
            except: text(o[2].Value.pszValue),
            script: text(o[3].Value.pszValue),
        })
    }
}

/// Sets all of it, and tells programs.
pub fn set_proxy(p: &Proxy) -> crate::Result<()> {
    let mut flags = PROXY_TYPE_DIRECT;
    for (on, f) in [
        (p.on, PROXY_TYPE_PROXY),
        (p.detect, PROXY_TYPE_AUTO_DETECT),
        (p.by_script, PROXY_TYPE_AUTO_PROXY_URL),
    ] {
        flags |= if on { f } else { 0 };
    }
    let mut server = crate::wide(&p.server);
    let mut except = crate::wide(&p.except);
    let mut script = crate::wide(&p.script);
    let mut o = all_options();
    o[0].Value.dwValue = flags;
    o[1].Value.pszValue = PWSTR(server.as_mut_ptr());
    o[2].Value.pszValue = PWSTR(except.as_mut_ptr());
    o[3].Value.pszValue = PWSTR(script.as_mut_ptr());
    let list = options(&mut o);
    // SAFETY: the list, its options and the strings outlive the calls that use them.
    unsafe {
        InternetSetOptionW(
            None,
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            Some((&list as *const INTERNET_PER_CONN_OPTION_LISTW).cast()),
            list.dwSize,
        )?;
        InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0)?;
        InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0)
    }
}

/// Deletes what programs that use Windows' own web parts kept: pages and pictures, and the
/// cookies and the history too when `all`. Browsers keep theirs themselves. How many there
/// were. Blocks.
/// <https://learn.microsoft.com/en-us/windows/win32/wininet/url-cache-manipulation>
pub fn clear_web_cache(all: bool) -> usize {
    let mut buf = vec![0u64; 1024]; // aligned for INTERNET_CACHE_ENTRY_INFOW
    let mut names: Vec<String> = Vec::new();
    let mut find: Option<windows::Win32::Foundation::HANDLE> = None;
    loop {
        let mut size = size_of_val(&buf[..]) as u32;
        let entry = Some(buf.as_mut_ptr().cast());
        // SAFETY: the buffer's size is passed with it; the handle is live.
        let r = unsafe {
            match find {
                None => FindFirstUrlCacheEntryW(PCWSTR::null(), entry, &mut size).map(Some),
                Some(h) => FindNextUrlCacheEntryW(h, entry, &mut size).map(|()| Some(h)),
            }
        };
        match r {
            Ok(h) => find = h,
            Err(_) if size as usize > size_of_val(&buf[..]) && size < 1 << 20 => {
                buf.resize((size as usize).div_ceil(8), 0);
                continue;
            }
            Err(_) => break,
        }
        // SAFETY: the buffer begins with an entry, whose strings are in it.
        unsafe {
            let e = &*buf.as_ptr().cast::<INTERNET_CACHE_ENTRY_INFOW>();
            let theirs = e.CacheEntryType & (COOKIE_CACHE_ENTRY | URLHISTORY_CACHE_ENTRY) != 0;
            if (all || !theirs) && !e.lpszSourceUrlName.is_null() {
                names.extend(e.lpszSourceUrlName.to_string());
            }
        }
    }
    if let Some(h) = find {
        // SAFETY: the handle from above, closed once.
        let _ = unsafe { FindCloseUrlCache(h) };
    }
    let gone = names.iter().filter(|n| {
        let w = crate::wide(n);
        // SAFETY: a NUL-terminated name.
        unsafe { DeleteUrlCacheEntryW(PCWSTR(w.as_ptr())) }.is_ok()
    });
    gone.count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exceptions_are_read_as_people_type_them() {
        assert_eq!(exceptions("a.b, *.c ;d", false), "a.b;*.c;d");
        assert_eq!(exceptions("a.b;<LOCAL>", true), "a.b;<local>");
        assert_eq!(exceptions("<local>", false), "");
    }

    /// Reads only.
    #[test]
    fn reads_connections_and_the_proxy() {
        let _ = list();
        proxy().unwrap();
    }

    #[test]
    fn what_is_typed_stays_text() {
        let c = add_command("Crow's", "x'; calc", "L2tp", "k'k");
        assert!(c.contains("-Name 'Crow''s' -ServerAddress 'x''; calc'"));
        // The key itself is on no command line.
        assert!(c.ends_with("-L2tpPsk $env:CROWSHELL_VPN_KEY"));
        assert!(add_command("a\u{2019}; b", "c", "Sstp", "").contains("'a\u{2019}\u{2019}; b'"));
        assert!(!add_command("a", "b", "Sstp", "k").contains("Psk"));
        let refused = add("a\"b", "c", 0, "", "", "");
        assert!(matches!(refused, Err(Failure::Said(_))));
    }
}
