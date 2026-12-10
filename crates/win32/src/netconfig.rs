//! How network adapters are set up: which are turned off, the DNS servers and addresses that
//! somebody typed in for them, and changing that (administrators only). Blocks: worker
//! threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-setinterfacednssettings>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-dns_interface_settings3>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-dns_doh_server_settings>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_interface_listw>
//! - <https://learn.microsoft.com/en-us/windows-server/networking/technologies/netsh/netsh-interface-ipv4>
//! - <https://learn.microsoft.com/en-us/windows-server/networking/technologies/netsh/netsh-interface-ipv6>

use std::net::{IpAddr, Ipv4Addr};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPROPTYPE};
use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    DNS_DOH_SERVER_SETTINGS, DNS_DOH_SERVER_SETTINGS_ENABLE, DNS_DOH_SERVER_SETTINGS_ENABLE_AUTO,
    DNS_INTERFACE_SETTINGS_VERSION3, DNS_INTERFACE_SETTINGS3, DNS_SERVER_PROPERTY,
    DNS_SERVER_PROPERTY_TYPES, DNS_SERVER_PROPERTY_VERSION1, DNS_SETTING_DOH, DNS_SETTING_IPV6,
    DNS_SETTING_NAMESERVER, DNS_SETTING_PROFILE_NAMESERVER, DnsServerDohProperty,
    FreeInterfaceDnsSettings, GetInterfaceDnsSettings, SetInterfaceDnsSettings,
};
use windows::Win32::NetworkManagement::Ndis::GUID_DEVINTERFACE_NET;
use windows::core::{PCWSTR, PWSTR};

use crate::adapters::{self, Adapter};
use crate::{elevated, netlist};

const ERROR_GEN_FAILURE: u32 = 31;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_FOUND: u32 = 1168;

fn fail(code: u32) -> crate::Error {
    WIN32_ERROR(code).to_hresult().into()
}

/// An adapter that is turned off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Off {
    /// Its device, for [`crate::devices::set_enabled`].
    pub device: String,
    pub name: String,
    /// It is plugged in somewhere, rather than made by a program.
    pub real: bool,
}

/// The adapters that are turned off.
pub fn turned_off() -> Vec<Off> {
    let all = crate::devices::list(false).unwrap_or_default();
    all.into_iter()
        .filter(|d| d.class.key == "Net" && d.state == crate::devices::State::Disabled)
        .map(|d| Off {
            real: ["PCI\\", "USB\\"].iter().any(|b| d.id.starts_with(b)),
            device: d.id,
            name: d.name,
        })
        .collect()
}

/// The device an adapter is, for [`crate::devices::set_enabled`].
pub fn device(guid: &str) -> Option<String> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let none = PCWSTR::null();
    let mut len = 0u32;
    // SAFETY: the out-pointer outlives the call; no device is all of them.
    let r = unsafe {
        CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_NET, none, flags)
    };
    let mut buf = vec![0u16; len as usize + 256];
    // SAFETY: the binding passes the buffer's length.
    let r2 =
        unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_NET, none, &mut buf, flags) };
    if r != CR_SUCCESS || r2 != CR_SUCCESS || guid.is_empty() {
        return None;
    }
    let want = guid.to_lowercase();
    // Their paths end in the adapter's GUID.
    let path = buf
        .split(|&u| u == 0)
        .map(String::from_utf16_lossy)
        .find(|p| p.to_lowercase().ends_with(&want))?;
    let path = crate::wide(&path);
    let mut id = [0u16; 256];
    let mut size = size_of_val(&id) as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: a NUL-terminated path; the buffer is as long as `size` says.
    let r = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(path.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(id.as_mut_ptr().cast()),
            &mut size,
            0,
        )
    };
    let n = id.iter().position(|&u| u == 0)?;
    (r == CR_SUCCESS && n > 0).then(|| String::from_utf16_lossy(&id[..n]))
}

/// How an adapter's DNS servers are asked.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Private {
    /// So that others on the way can read it.
    #[default]
    No,
    /// Over HTTPS, by Windows' own list of servers that can.
    Known,
    /// Over HTTPS, at this address ("https://dns.example/dns-query").
    At(String),
}

/// The DNS servers somebody typed in for an adapter.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Dns {
    /// Empty: the router says which.
    pub servers: Vec<IpAddr>,
    /// The first one's.
    pub private: Private,
}

fn status(e: WIN32_ERROR) -> crate::Result<()> {
    match e {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

/// The DNS servers typed in for an adapter, IPv4's or IPv6's.
pub fn dns(guid: &str, v6: bool) -> crate::Result<Dns> {
    let id = netlist::guid(guid).ok_or_else(|| fail(ERROR_INVALID_PARAMETER))?;
    let mut s = DNS_INTERFACE_SETTINGS3 {
        Version: DNS_INTERFACE_SETTINGS_VERSION3,
        Flags: if v6 { DNS_SETTING_IPV6.into() } else { 0 },
        ..Default::default()
    };
    // SAFETY: the structure is of the version it says. What the call put into it is read
    // before it is freed, once.
    unsafe {
        let p = (&raw mut s).cast();
        status(GetInterfaceDnsSettings(id, p))?;
        let mut out = Dns::default();
        let typed = |p: PWSTR| match p.is_null() {
            true => Vec::new(),
            false => addresses(&p.to_string().unwrap_or_default()),
        };
        out.servers = typed(s.ProfileNameServer);
        let (mut n, mut props) = (s.cProfileServerProperties, s.ProfileServerProperties);
        if out.servers.is_empty() {
            out.servers = typed(s.NameServer);
            (n, props) = (s.cServerProperties, s.ServerProperties);
        }
        if n > 0 && !props.is_null() {
            let p: &DNS_SERVER_PROPERTY = &*props;
            if p.Type == DnsServerDohProperty && !p.Property.DohSettings.is_null() {
                let d: &DNS_DOH_SERVER_SETTINGS = &*p.Property.DohSettings;
                let on = |f: u32| d.Flags & u64::from(f) != 0;
                if on(DNS_DOH_SERVER_SETTINGS_ENABLE_AUTO) {
                    out.private = Private::Known;
                } else if on(DNS_DOH_SERVER_SETTINGS_ENABLE) && !d.Template.is_null() {
                    out.private = Private::At(d.Template.to_string().unwrap_or_default());
                }
            }
        }
        FreeInterfaceDnsSettings((&raw mut s).cast());
        Ok(out)
    }
}

/// The addresses in a text, with spaces or commas between them; what is none is left out.
fn addresses(s: &str) -> Vec<IpAddr> {
    s.split([' ', ',', ';'])
        .filter_map(|a| a.parse().ok())
        .collect()
}

/// Reads typed DNS servers: IPv4's, then IPv6's. `Err` says what is wrong.
pub fn parse_servers(s: &str) -> Result<(Vec<IpAddr>, Vec<IpAddr>), String> {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    for a in s.split([' ', ',', ';']).filter(|a| !a.is_empty()) {
        match a.parse::<IpAddr>() {
            Ok(i) if i.is_unspecified() || i.is_multicast() => {
                return Err(format!("{a} can't be a server's address"));
            }
            Ok(i @ IpAddr::V4(_)) => v4.push(i),
            Ok(i) => v6.push(i),
            Err(_) => return Err(format!("{a} is not an address, such as 1.1.1.1")),
        }
    }
    match v4.is_empty() && v6.is_empty() {
        true => Err("Type an address, such as 1.1.1.1".into()),
        false => Ok((v4, v6)),
    }
}

/// Sets an adapter's DNS servers, IPv4's or IPv6's; none: the router's. Administrators only.
pub fn set_dns(guid: &str, v6: bool, servers: &[IpAddr], private: &Private) -> crate::Result<()> {
    let id = netlist::guid(guid).ok_or_else(|| fail(ERROR_INVALID_PARAMETER))?;
    let list: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
    let mut list = crate::wide(&list.join(","));
    let mut none = [0u16];
    let mut template = match private {
        Private::At(t) => crate::wide(t),
        _ => Vec::new(),
    };
    let mut doh = DNS_DOH_SERVER_SETTINGS {
        Template: match private {
            Private::At(_) => PWSTR(template.as_mut_ptr()),
            _ => PWSTR::null(),
        },
        Flags: match private {
            Private::At(_) => DNS_DOH_SERVER_SETTINGS_ENABLE.into(),
            _ => DNS_DOH_SERVER_SETTINGS_ENABLE_AUTO.into(),
        },
    };
    let mut props: Vec<DNS_SERVER_PROPERTY> = match private {
        Private::No => Vec::new(),
        _ => (0..servers.len() as u32)
            .map(|i| DNS_SERVER_PROPERTY {
                Version: DNS_SERVER_PROPERTY_VERSION1,
                ServerIndex: i,
                Type: DnsServerDohProperty,
                Property: DNS_SERVER_PROPERTY_TYPES {
                    DohSettings: &mut doh,
                },
            })
            .collect(),
    };
    let mut flags = DNS_SETTING_NAMESERVER | DNS_SETTING_PROFILE_NAMESERVER;
    if v6 {
        flags |= DNS_SETTING_IPV6;
    }
    if !servers.is_empty() {
        flags |= DNS_SETTING_DOH;
    }
    let s = DNS_INTERFACE_SETTINGS3 {
        Version: DNS_INTERFACE_SETTINGS_VERSION3,
        Flags: flags.into(),
        NameServer: PWSTR(list.as_mut_ptr()),
        // What Windows' Settings may have set for this network alone goes.
        ProfileNameServer: PWSTR(none.as_mut_ptr()),
        cServerProperties: props.len() as u32,
        ServerProperties: match props.is_empty() {
            true => core::ptr::null_mut(),
            false => props.as_mut_ptr(),
        },
        ..Default::default()
    };
    // SAFETY: the structure is of the version it says; everything it points at outlives the
    // call.
    status(unsafe { SetInterfaceDnsSettings(id, (&raw const s).cast()) })
}

/// An address typed in for an adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub address: IpAddr,
    /// The bits of it that are the network's.
    pub bits: u8,
    pub gateway: Option<IpAddr>,
}

impl Fixed {
    /// Reads what was typed: an address, the network's part of it ("24", or a mask such as
    /// 255.255.255.0) and the router, which may be missing. `Err` says what is wrong.
    pub fn parse(address: &str, net: &str, gateway: &str, v6: bool) -> Result<Self, String> {
        let example = if v6 { "2001:db8::5" } else { "192.168.1.50" };
        let read = |s: &str| -> Result<IpAddr, String> {
            let s = s.trim();
            let ip: IpAddr = s
                .parse()
                .map_err(|_| format!("\u{201C}{s}\u{201D} is not an address, such as {example}"))?;
            if ip.is_ipv6() != v6 {
                let v = if v6 { 6 } else { 4 };
                return Err(format!("{ip} is not an IPv{v} address, such as {example}"));
            }
            if ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() {
                return Err(format!("{ip} can't be used for this"));
            }
            Ok(ip)
        };
        let address = read(address)?;
        let net = net.trim().trim_start_matches('/');
        let most = if v6 { 128 } else { 30 };
        let bits = match (net.parse::<u8>(), net.parse::<Ipv4Addr>()) {
            (Ok(n), _) => Some(n),
            (_, Ok(m)) if !v6 => {
                let m = u32::from(m);
                (m.leading_ones() + m.trailing_zeros() == 32).then_some(m.leading_ones() as u8)
            }
            _ => None,
        };
        let Some(bits) = bits.filter(|b| (1..=most).contains(b)) else {
            return Err(match v6 {
                true => "The network's part is a number, mostly 64".into(),
                false => "The network's part is a mask such as 255.255.255.0, or 24".into(),
            });
        };
        let gateway = match gateway.trim() {
            "" => None,
            g => Some(read(g)?),
        };
        let f = Self {
            address,
            bits,
            gateway,
        };
        if let IpAddr::V4(a) = address {
            let host = !u32::from(f.mask());
            let mine = u32::from(a) & host;
            if mine == 0 || mine == host {
                return Err(format!("{a} is the network's own, not for a PC"));
            }
        }
        match gateway {
            Some(g) if g == address => Err("The router can't have this PC's address".into()),
            // IPv6 routers mostly have an address that holds on the cable alone.
            Some(g) if !f.holds(g) && !v6 => {
                Err(format!("The router {g} is not in the network of {address}"))
            }
            _ => Ok(f),
        }
    }

    fn holds(&self, ip: IpAddr) -> bool {
        match (self.address, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                let mask = u32::from(self.mask());
                u32::from(a) & mask == u32::from(b) & mask
            }
            _ => false,
        }
    }

    /// The mask of an IPv4 network.
    fn mask(&self) -> Ipv4Addr {
        let host = 32u32.saturating_sub(self.bits.into());
        Ipv4Addr::from(u32::MAX.checked_shl(host).unwrap_or(0))
    }
}

/// What `netsh` is told to give adapter `index` an address, and whether that has to work.
fn fix(index: u32, f: &Fixed) -> Vec<(String, bool)> {
    match f.address {
        IpAddr::V4(a) => {
            let gateway = match f.gateway {
                Some(g) => g.to_string(),
                None => "none".into(),
            };
            let c = format!(
                "interface ipv4 set address name={index} source=static address={a} \
                 mask={} gateway={gateway}",
                f.mask()
            );
            vec![(c, true)]
        }
        IpAddr::V6(a) => {
            let c = format!(
                "interface ipv6 add address interface={index} address={a}/{}",
                f.bits
            );
            let mut v = vec![(c, true)];
            if let Some(g) = f.gateway {
                let c =
                    format!("interface ipv6 add route prefix=::/0 interface={index} nexthop={g}");
                v.push((c, true));
            }
            v
        }
    }
}

/// What `netsh` is told for an adapter to get its addresses from the router again.
fn automatic(a: &Adapter, v6: bool) -> Vec<(String, bool)> {
    if !v6 {
        let c = format!("interface ipv4 set address name={} source=dhcp", a.index);
        // netsh takes it for a mistake where it is so already.
        return if a.dhcp { vec![] } else { vec![(c, true)] };
    }
    let i = a.index6;
    let mut v = Vec::new();
    for (ip, _) in a.typed(true) {
        let c = format!("interface ipv6 delete address interface={i} address={ip}");
        v.push((c, true));
    }
    let typed = !v.is_empty();
    for g in a.gateways.iter().filter(|g| typed && g.is_ipv6()) {
        // One that the router announced can't be deleted, nor need it be.
        let c = format!("interface ipv6 delete route prefix=::/0 interface={i} nexthop={g}");
        v.push((c, false));
    }
    v
}

fn netsh(commands: &[(String, bool)]) -> crate::Result<()> {
    let program = elevated::system32("netsh.exe");
    for (c, needed) in commands {
        let code = elevated::quietly(&program, c)?;
        if code != 0 && *needed {
            return Err(fail(ERROR_GEN_FAILURE)); // netsh's code says no more
        }
    }
    Ok(())
}

fn find(guid: &str) -> crate::Result<Adapter> {
    let mut all = adapters::list().into_iter();
    all.find(|a| a.guid.eq_ignore_ascii_case(guid))
        .ok_or_else(|| fail(ERROR_NOT_FOUND))
}

/// Gives an adapter the address `to`, or (without one) lets the router give it one.
/// Administrators only.
pub fn set_address(guid: &str, v6: bool, to: Option<&Fixed>) -> crate::Result<()> {
    let a = find(guid)?;
    let mut commands = Vec::new();
    if v6 || to.is_none() {
        commands = automatic(&a, v6);
    }
    if let Some(f) = to {
        commands.extend(fix(if v6 { a.index6 } else { a.index }, f));
    }
    netsh(&commands)
}

/// The largest packet an adapter sends. Administrators only.
pub fn set_mtu(guid: &str, mtu: u32) -> crate::Result<()> {
    let a = find(guid)?;
    let set = |v: &str, i: u32| {
        format!("interface {v} set subinterface interface={i} mtu={mtu} store=persistent")
    };
    let mut commands = vec![(set("ipv4", a.index), true)];
    if a.index6 != 0 && mtu >= 1280 {
        commands.push((set("ipv6", a.index6), false));
    }
    netsh(&commands)
}

/// Gives an adapter another name. Administrators only.
pub fn rename(guid: &str, to: &str) -> crate::Result<()> {
    let from = find(guid)?.name;
    if !good_name(&from) || !good_name(to) {
        return Err(fail(ERROR_INVALID_PARAMETER));
    }
    let c = format!("interface set interface name=\"{from}\" newname=\"{to}\"");
    netsh(&[(c, true)])
}

/// Whether an adapter may be called that.
pub fn good_name(s: &str) -> bool {
    let odd = |c: char| c.is_control() || "\"\\/:*?<>|".contains(c);
    !s.trim().is_empty() && s.len() <= 200 && !s.chars().any(odd)
}

/// Windows' network as it came: what programs put between it and themselves, and every
/// adapter's addresses. Done after a restart. Administrators only.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-server/networking/reset-tcp-ip>
pub fn reset() -> crate::Result<()> {
    // Resetting the addresses ends in an error for the one key that Windows keeps to itself.
    netsh(&[
        ("winsock reset".into(), true),
        ("interface ipv4 reset".into(), false),
        ("interface ipv6 reset".into(), false),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_checked_before_they_are_used() {
        let f = Fixed::parse("192.168.1.50", "255.255.255.0", "192.168.1.1", false).unwrap();
        assert_eq!(f.bits, 24);
        assert_eq!(f.mask().to_string(), "255.255.255.0");
        let same = Fixed::parse(" 192.168.1.50", "/24", "192.168.1.1 ", false);
        assert_eq!(same, Ok(f));
        let bad = |a, n, g, v6| Fixed::parse(a, n, g, v6).is_err();
        assert!(bad("192.168.1.50", "255.0.255.0", "", false));
        assert!(bad("192.168.1.50", "24", "192.168.2.1", false));
        assert!(bad("192.168.1.50", "24", "192.168.1.50", false));
        assert!(bad("192.168.1.0", "24", "", false));
        assert!(bad("192.168.1.255", "24", "", false));
        assert!(bad("192.168.1.300", "24", "", false));
        assert!(bad("192.168.1.50", "0", "", false) && bad("192.168.1.50", "99", "", false));
        assert!(bad("fe80::1", "24", "", false) && bad("192.168.1.5", "64", "", true));
        assert!(bad("224.0.0.1", "24", "", false) && bad("1.2.3.4 & calc", "24", "", false));
        assert!(!bad("10.0.0.5", "8", "", false));
        assert!(!bad("2001:db8::5", "64", "fe80::1", true));
        let c = fix(12, &f);
        assert_eq!(c.len(), 1);
        assert!(c[0].0.ends_with(
            "name=12 source=static address=192.168.1.50 mask=255.255.255.0 gateway=192.168.1.1"
        ));
        let six = Fixed::parse("2001:db8::5", "64", "fe80::1", true).unwrap();
        assert!(fix(7, &six)[1].0.ends_with("interface=7 nexthop=fe80::1"));
    }

    #[test]
    fn servers_are_sorted_by_kind() {
        let (a, b) = parse_servers("1.1.1.1, 2606:4700:4700::1111; 1.0.0.1").unwrap();
        assert_eq!((a.len(), b.len()), (2, 1));
        assert!(parse_servers(" ").is_err() && parse_servers("one.one").is_err());
        assert!(parse_servers("0.0.0.0").is_err());
    }

    #[test]
    fn names_stay_names() {
        assert!(good_name("Ethernet 2") && good_name("Büro"));
        assert!(!good_name("a\" admin=disabled") && !good_name(" ") && !good_name("x\\"));
    }

    #[test]
    fn automatic_only_undoes_what_was_typed() {
        let mut a = Adapter {
            index: 5,
            index6: 5,
            dhcp: true,
            gateways: vec!["fe80::1".parse().unwrap()],
            addresses: vec![
                ("fe80::5".parse().unwrap(), 64, true),
                ("2001:db8::5".parse().unwrap(), 64, false),
            ],
            ..Default::default()
        };
        assert!(automatic(&a, false).is_empty() && automatic(&a, true).is_empty());
        a.addresses[1].2 = true;
        let c = automatic(&a, true);
        assert_eq!(c.len(), 2);
        assert!(c[0].0.ends_with("address=2001:db8::5") && !c[1].1);
        a.dhcp = false;
        assert!(automatic(&a, false)[0].0.ends_with("source=dhcp"));
    }

    /// Reads only.
    #[test]
    fn reads_what_was_typed_in() {
        for a in adapters::list() {
            for v6 in [false, true] {
                let _ = dns(&a.guid, v6);
            }
            let _ = device(&a.guid);
        }
        assert!(device("{00000000-0000-0000-0000-000000000000}").is_none());
        assert!(dns("nonsense", false).is_err());
    }
}
