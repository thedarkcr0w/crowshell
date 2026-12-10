//! Network adapters with their addresses (Settings > Network): name, kind, status, link speed,
//! MAC, IPv4/IPv6 addresses, gateways and DNS servers. Read-only: [`crate::netconfig`] changes them.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getadaptersaddresses>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/iptypes/ns-iptypes-ip_adapter_addresses_lh>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-mib_if_row2>

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, IpPrefixOriginManual, SOCKET_ADDRESS,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Ethernet,
    WiFi,
    Loopback,
    Tunnel,
    Cellular,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Ethernet => "Ethernet",
            Kind::WiFi => "Wi-Fi",
            Kind::Loopback => "Loopback",
            Kind::Tunnel => "Tunnel",
            Kind::Cellular => "Cellular",
            Kind::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Adapter {
    /// Its interface index, 0 without IPv4.
    pub index: u32,
    /// "Ethernet", "Wi-Fi 2" ...
    pub name: String,
    /// The hardware's description ("Realtek Gaming 2.5GbE Family Controller").
    pub description: String,
    pub kind: Kind,
    pub up: bool,
    /// Link speed, bits per second (receive); `None` when unknown.
    pub speed: Option<u64>,
    /// "AA-BB-CC-DD-EE-FF"; empty for virtual adapters without one.
    pub mac: String,
    pub ipv4: Vec<Ipv4Addr>,
    pub ipv6: Vec<Ipv6Addr>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    pub dns_suffix: String,
    pub mtu: u32,
    /// "{...}".
    pub guid: String,
    /// A piece of hardware with a plug or an antenna, rather than something programs made.
    pub real: bool,
    /// It asks the router for its IPv4 address.
    pub dhcp: bool,
    /// Every address, the bits of its network, and whether it was typed in by somebody.
    pub addresses: Vec<(IpAddr, u8, bool)>,
    /// Bytes since it came up.
    pub sent: u64,
    pub received: u64,
    /// The interface index for IPv6, 0 without it.
    pub index6: u32,
}

/// Reads a SOCKET_ADDRESS as an IP address.
fn ip(sa: &SOCKET_ADDRESS) -> Option<IpAddr> {
    if sa.lpSockaddr.is_null() {
        return None;
    }
    let len = sa.iSockaddrLength.max(0) as usize;
    // SAFETY: the system points `lpSockaddr` at `iSockaddrLength` bytes inside the adapter
    // buffer, which outlives this call.
    let b = unsafe { core::slice::from_raw_parts(sa.lpSockaddr as *const u8, len) };
    let family = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
    if family == AF_INET.0 {
        // SOCKADDR_IN: family, port, then the address at offset 4.
        let a = b.get(4..8)?;
        Some(IpAddr::V4(Ipv4Addr::new(a[0], a[1], a[2], a[3])))
    } else if family == AF_INET6.0 {
        // SOCKADDR_IN6: family, port, flow info, then the address at offset 8.
        let a: [u8; 16] = b.get(8..24)?.try_into().ok()?;
        Some(IpAddr::V6(Ipv6Addr::from(a)))
    } else {
        None
    }
}

fn kind(if_type: u32) -> Kind {
    // IANA ifType values used by IP_ADAPTER_ADDRESSES (IF_TYPE_*).
    match if_type {
        6 => Kind::Ethernet,
        71 => Kind::WiFi,
        24 => Kind::Loopback,
        131 => Kind::Tunnel,
        243 | 244 => Kind::Cellular,
        _ => Kind::Other,
    }
}

impl Adapter {
    /// The addresses somebody typed in, with the bits of their network.
    pub fn typed(&self, v6: bool) -> Vec<(IpAddr, u8)> {
        // Windows calls the address that only holds on the cable typed in, too.
        let own = |ip: &IpAddr| matches!(ip, IpAddr::V6(x) if x.segments()[0] == 0xfe80);
        let all = self.addresses.iter();
        all.filter(|a| a.2 && a.0.is_ipv6() == v6 && !own(&a.0))
            .map(|a| (a.0, a.1))
            .collect()
    }
}

/// Of every interface: its GUID, whether it is hardware, and bytes sent and received.
fn counters() -> Vec<(String, bool, u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = core::ptr::null_mut();
    // SAFETY: on success `table` is the system's, freed below.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return Vec::new();
    }
    // SAFETY: the table holds `NumEntries` rows from `Table` on.
    let rows = unsafe {
        core::slice::from_raw_parts(
            (&raw const (*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let out = rows
        .iter()
        .map(|r| {
            // HardwareInterface is bit 0, ConnectorPresent bit 2.
            let hardware = r.InterfaceAndOperStatusFlags._bitfield & 0b101 == 0b101;
            let guid = crate::netlist::guid_text(&r.InterfaceGuid);
            (guid, hardware, r.OutOctets, r.InOctets)
        })
        .collect();
    // SAFETY: the table the call above made, freed once.
    unsafe { FreeMibTable(table.cast()) };
    out
}

/// All adapters, connected ones first. Loopback and tunnels are left out.
pub fn list() -> Vec<Adapter> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 32 * 1024;
    let counters = counters();
    for _ in 0..3 {
        // u64 storage keeps the buffer aligned for IP_ADAPTER_ADDRESSES_LH.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        // SAFETY: `buf` holds `size` bytes; on overflow `size` says how much is needed.
        let err =
            unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(head), &mut size) };
        if err == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if err != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cur = head as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            // SAFETY: a list the call wrote into `buf`, linked by `Next`.
            let a = unsafe { &*cur };
            cur = a.Next;
            let k = kind(a.IfType);
            if matches!(k, Kind::Loopback | Kind::Tunnel) {
                continue;
            }
            // SAFETY: NUL-terminated strings inside `buf`.
            let s = |p: windows::core::PWSTR| unsafe { p.to_string() }.unwrap_or_default();
            let mac = a.PhysicalAddress[..(a.PhysicalAddressLength as usize).min(8)]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join("-");
            let (mut ipv4, mut ipv6) = (Vec::new(), Vec::new());
            let mut addresses = Vec::new();
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                // SAFETY: as above.
                let x = unsafe { &*u };
                if let Some(i) = ip(&x.Address) {
                    let typed = x.PrefixOrigin == IpPrefixOriginManual;
                    addresses.push((i, x.OnLinkPrefixLength, typed));
                }
                match ip(&x.Address) {
                    Some(IpAddr::V4(v)) => ipv4.push(v),
                    Some(IpAddr::V6(v)) => ipv6.push(v),
                    None => {}
                }
                u = x.Next;
            }
            let mut gateways = Vec::new();
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                // SAFETY: as above.
                let x = unsafe { &*g };
                gateways.extend(ip(&x.Address));
                g = x.Next;
            }
            let mut dns = Vec::new();
            let mut d = a.FirstDnsServerAddress;
            while !d.is_null() {
                // SAFETY: as above.
                let x = unsafe { &*d };
                dns.extend(ip(&x.Address));
                d = x.Next;
            }
            let up = a.OperStatus.0 == 1; // IfOperStatusUp
            // SAFETY: a NUL-terminated string inside `buf`.
            let guid = unsafe { a.AdapterName.to_string() }.unwrap_or_default();
            let count = counters.iter().find(|c| c.0.eq_ignore_ascii_case(&guid));
            out.push(Adapter {
                // SAFETY: the union holds the length and the index in every variant.
                index: unsafe { a.Anonymous1.Anonymous.IfIndex },
                name: s(a.FriendlyName),
                description: s(a.Description),
                kind: k,
                up,
                speed: (a.ReceiveLinkSpeed != u64::MAX && a.ReceiveLinkSpeed > 0)
                    .then_some(a.ReceiveLinkSpeed),
                mac,
                ipv4,
                ipv6,
                gateways,
                dns,
                dns_suffix: s(a.DnsSuffix),
                mtu: a.Mtu,
                real: count.is_some_and(|c| c.1),
                // SAFETY: every variant is these flags; Dhcpv4Enabled is 4.
                dhcp: unsafe { a.Anonymous2.Flags } & 4 != 0,
                addresses,
                sent: count.map_or(0, |c| c.2),
                received: count.map_or(0, |c| c.3),
                index6: a.Ipv6IfIndex,
                guid,
            });
        }
        out.sort_by_key(|a| (!a.up, a.gateways.is_empty(), a.name.to_lowercase()));
        return out;
    }
    Vec::new()
}

/// "2.5 Gbps", "100 Mbps".
pub fn speed_text(bps: u64) -> String {
    if bps >= 1_000_000_000 {
        let g = bps as f64 / 1e9;
        if g.fract() == 0.0 {
            format!("{g:.0} Gbps")
        } else {
            format!("{g:.1} Gbps")
        }
    } else {
        format!("{} Mbps", bps / 1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_adapters() {
        let all = list();
        assert!(all.iter().all(|a| !a.name.is_empty()));
        assert_eq!(speed_text(2_500_000_000), "2.5 Gbps");
        assert_eq!(speed_text(1_000_000_000), "1 Gbps");
        assert_eq!(speed_text(100_000_000), "100 Mbps");
        eprintln!("{all:#?}");
    }
}
