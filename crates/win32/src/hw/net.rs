//! Network interfaces' counters, ping, and the connections of a process.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getiftable2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icmpapi/nf-icmpapi-icmpsendecho>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedudptable>

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable2, ICMP_ECHO_REPLY,
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, MIB_IF_TABLE2, TCP_TABLE_OWNER_PID_ALL,
    UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use super::{le_u16, le_u32};

/// Counters of one hardware interface that is connected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Interface {
    /// Which one it is, for [`traffic`].
    pub luid: u64,
    /// "Ethernet".
    pub alias: String,
    pub description: String,
    pub wireless: bool,
    /// Link speed, bits per second.
    pub receive_speed: u64,
    pub transmit_speed: u64,
    /// Totals since the interface came up.
    pub in_bytes: u64,
    pub out_bytes: u64,
    pub in_packets: u64,
    pub out_packets: u64,
    pub in_errors: u64,
    pub out_errors: u64,
    pub in_discards: u64,
    pub out_discards: u64,
}

fn text(units: &[u16]) -> String {
    let n = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..n])
}

/// Hardware interfaces that are up.
pub fn interfaces() -> Vec<Interface> {
    let mut table: *mut MIB_IF_TABLE2 = core::ptr::null_mut();
    // SAFETY: on success `table` is the system's, freed below.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return Vec::new();
    }
    // SAFETY: the table holds `NumEntries` rows from `Table` on.
    let rows = unsafe {
        core::slice::from_raw_parts(
            (&raw const (*table).Table)
                .cast::<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let out = rows
        .iter()
        .filter(|r| {
            // HardwareInterface (bit 0) and not a filter over one (bit 1); up.
            let f = r.InterfaceAndOperStatusFlags._bitfield;
            f & 1 != 0 && f & 2 == 0 && r.OperStatus.0 == 1
        })
        .map(|r| Interface {
            // SAFETY: both views of an NET_LUID are the same 64 bits.
            luid: unsafe { r.InterfaceLuid.Value },
            alias: text(&r.Alias),
            description: text(&r.Description),
            wireless: r.Type == 71,
            receive_speed: r.ReceiveLinkSpeed,
            transmit_speed: r.TransmitLinkSpeed,
            in_bytes: r.InOctets,
            out_bytes: r.OutOctets,
            in_packets: r.InUcastPkts + r.InNUcastPkts,
            out_packets: r.OutUcastPkts + r.OutNUcastPkts,
            in_errors: r.InErrors,
            out_errors: r.OutErrors,
            in_discards: r.InDiscards,
            out_discards: r.OutDiscards,
        })
        .collect();
    // SAFETY: the table the call above made, freed once.
    unsafe { FreeMibTable(table.cast()) };
    out
}

/// Bytes received and sent by one interface so far: a thirtieth of what asking for all of
/// them takes.
/// <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getifentry2>
pub fn traffic(luid: u64) -> Option<(u64, u64)> {
    use windows::Win32::NetworkManagement::IpHelper::{GetIfEntry2, MIB_IF_ROW2};
    use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: NET_LUID_LH { Value: luid },
        ..Default::default()
    };
    // SAFETY: the row names the interface by its LUID and outlives the call.
    unsafe { GetIfEntry2(&mut row) }.ok().ok()?;
    Some((row.InOctets, row.OutOctets))
}

/// The round trip to `to` in milliseconds; `None` when it does not answer in time. Blocks.
pub fn ping(to: Ipv4Addr, timeout_ms: u32) -> Option<f64> {
    // SAFETY: a handle closed below.
    let h = unsafe { IcmpCreateFile() }.ok()?;
    let data = *b"CrowShell latency check 00000000";
    let mut reply = [0u64; 32]; // the reply, the data echoed, and eight spare bytes
    let start = std::time::Instant::now();
    // SAFETY: a live handle; the buffers and their sizes are passed together.
    let n = unsafe {
        IcmpSendEcho(
            h,
            u32::from_ne_bytes(to.octets()),
            data.as_ptr().cast(),
            data.len() as u16,
            None,
            reply.as_mut_ptr().cast(),
            size_of_val(&reply) as u32,
            timeout_ms,
        )
    };
    let took = start.elapsed().as_secs_f64() * 1000.0;
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { IcmpCloseHandle(h) };
    // SAFETY: at least one reply was written at the start of the aligned buffer.
    let status = (n > 0).then(|| unsafe { (*reply.as_ptr().cast::<ICMP_ECHO_REPLY>()).Status });
    // The reply's own figure is whole milliseconds: too coarse for a router a cable away.
    (status == Some(0)).then_some(took)
}

/// One open connection or listening port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub tcp: bool,
    pub local: SocketAddr,
    /// `None` for a listening port and for UDP.
    pub remote: Option<SocketAddr>,
    pub state: &'static str,
    pub pid: u32,
}

fn tcp_state(s: u32) -> &'static str {
    match s {
        1 => "closed",
        2 => "listening",
        3 => "connecting",
        4 => "accepting",
        5 => "established",
        6..=8 => "closing",
        9 => "closing",
        10 => "closing",
        11 => "time wait",
        12 => "deleting",
        _ => "",
    }
}

/// Reads a table call into a buffer of the size it asks for.
fn table(call: impl Fn(Option<*mut core::ffi::c_void>, &mut u32) -> u32) -> Vec<u8> {
    const MORE: u32 = 122; // ERROR_INSUFFICIENT_BUFFER
    let mut size = 0u32;
    if call(None, &mut size) != MORE {
        return Vec::new();
    }
    for _ in 0..4 {
        size += 2048; // it may have grown since
        let mut buf = vec![0u32; (size as usize).div_ceil(4)];
        match call(Some(buf.as_mut_ptr().cast()), &mut size) {
            0 => return buf.iter().flat_map(|w| w.to_le_bytes()).collect(),
            MORE => continue,
            _ => break,
        }
    }
    Vec::new()
}

/// A port in the low half of a field, in network order.
fn port(b: &[u8], at: usize) -> Option<u16> {
    le_u16(b, at).map(u16::swap_bytes)
}

fn v4(b: &[u8], at: usize) -> Option<IpAddr> {
    let a: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(a)))
}

fn v6(b: &[u8], at: usize) -> Option<IpAddr> {
    let a: [u8; 16] = b.get(at..at + 16)?.try_into().ok()?;
    Some(IpAddr::V6(Ipv6Addr::from(a)))
}

/// Reads the rows of a table: `row` bytes each after the count.
fn rows(b: &[u8], row: usize, f: impl Fn(&[u8]) -> Option<Connection>) -> Vec<Connection> {
    let n = le_u32(b, 0).unwrap_or(0) as usize;
    (0..n)
        .map_while(|i| b.get(4 + i * row..4 + (i + 1) * row))
        .filter_map(f)
        .collect()
}

/// Every TCP connection and UDP port of one process.
pub fn connections(pid: u32) -> Vec<Connection> {
    let tcp = |family: u16| {
        table(|p, size| {
            // SAFETY: a buffer with its size, or a size query.
            unsafe {
                GetExtendedTcpTable(p, size, false, family as u32, TCP_TABLE_OWNER_PID_ALL, 0)
            }
        })
    };
    let udp = |family: u16| {
        table(|p, size| {
            // SAFETY: as above.
            unsafe { GetExtendedUdpTable(p, size, false, family as u32, UDP_TABLE_OWNER_PID, 0) }
        })
    };
    let tcp_row = |pid, state: u32, local, remote| {
        Some(Connection {
            tcp: true,
            local,
            remote: (state != 2).then_some(remote),
            state: tcp_state(state),
            pid,
        })
    };
    let udp_row = |pid, local| {
        Some(Connection {
            tcp: false,
            local,
            remote: None,
            state: "",
            pid,
        })
    };
    // MIB_TCPROW_OWNER_PID, MIB_TCP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID.
    let mut out = rows(&tcp(AF_INET.0), 24, |r| {
        tcp_row(
            le_u32(r, 20)?,
            le_u32(r, 0)?,
            SocketAddr::new(v4(r, 4)?, port(r, 8)?),
            SocketAddr::new(v4(r, 12)?, port(r, 16)?),
        )
    });
    out.extend(rows(&tcp(AF_INET6.0), 56, |r| {
        tcp_row(
            le_u32(r, 52)?,
            le_u32(r, 48)?,
            SocketAddr::new(v6(r, 0)?, port(r, 20)?),
            SocketAddr::new(v6(r, 24)?, port(r, 44)?),
        )
    }));
    out.extend(rows(&udp(AF_INET.0), 12, |r| {
        udp_row(le_u32(r, 8)?, SocketAddr::new(v4(r, 0)?, port(r, 4)?))
    }));
    out.extend(rows(&udp(AF_INET6.0), 28, |r| {
        udp_row(le_u32(r, 24)?, SocketAddr::new(v6(r, 0)?, port(r, 20)?))
    }));
    out.retain(|c| c.pid == pid);
    out.sort_by_key(|c| (c.state != "established", !c.tcp, c.local.port()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_connection_row() {
        let mut b = vec![0u8; 4 + 24];
        b[0] = 1;
        b[4] = 5; // established
        b[8..12].copy_from_slice(&[10, 0, 0, 2]);
        b[12..14].copy_from_slice(&443u16.to_be_bytes());
        b[24..28].copy_from_slice(&77u32.to_le_bytes());
        let r = rows(&b, 24, |r| {
            Some(Connection {
                tcp: true,
                local: SocketAddr::new(v4(r, 4)?, port(r, 8)?),
                remote: None,
                state: tcp_state(le_u32(r, 0)?),
                pid: le_u32(r, 20)?,
            })
        });
        assert_eq!(r[0].local.to_string(), "10.0.0.2:443");
        assert_eq!((r[0].state, r[0].pid), ("established", 77));
    }

    #[test]
    fn sees_a_port_this_process_opens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let mine = connections(std::process::id());
        assert!(
            mine.iter()
                .any(|c| c.tcp && c.local == at && c.state == "listening")
        );
    }

    #[test]
    fn lists_interfaces() {
        for i in interfaces() {
            eprintln!("{i:?}");
        }
    }
}
