//! What the pages about the network do as an administrator: this program runs itself elevated
//! for one thing (`--net WHAT FIELDS`), after Windows asked the user. The fields travel as
//! hexadecimal digits, so nothing typed is ever read as part of a command line.

use std::net::IpAddr;

use crow_win32::netconfig::{self, Fixed, Private};
use crow_win32::wifi::Wifi;
use crow_win32::wifi::saved::Address;
use crow_win32::{devices, elevated, firewall, netlist, remote, shares};

use crate::page::Note;

/// Between the fields.
const NEXT: char = '\u{1f}';
const ERROR_INVALID_PARAMETER: u32 = 87;

fn pack(fields: &[&str]) -> String {
    let all = fields.join(&NEXT.to_string());
    let hex: String = all.bytes().map(|b| format!("{b:02x}")).collect();
    match hex.is_empty() {
        true => "-".into(),
        false => hex,
    }
}

fn unpack(s: &str) -> Option<Vec<String>> {
    if s == "-" {
        return Some(vec![String::new()]);
    }
    let digits: Vec<u8> = s.bytes().collect();
    let bytes: Option<Vec<u8>> = digits
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect();
    let all = String::from_utf8(bytes?).ok()?;
    Some(all.split(NEXT).map(str::to_string).collect())
}

/// Does it. Blocks: worker threads only.
pub fn ask(what: &str, fields: &[&str]) -> crow_win32::Result<()> {
    let args = format!("--net {what} {}", pack(fields));
    elevated::run(&elevated::this()?, &args).and_then(elevated::error_of)
}

/// Reads what only an administrator may. Blocks: worker threads only.
pub fn read(what: &str, fields: &[&str]) -> crow_win32::Result<String> {
    elevated::ask(|pipe| format!("--net {what} {} {pipe}", pack(fields)))
}

/// What to say afterwards; `good` may be empty.
pub fn note(r: crow_win32::Result<()>, good: &str) -> Note {
    match r {
        Ok(()) if good.is_empty() => None,
        Ok(()) => Some((good.into(), false)),
        Err(e) if elevated::cancelled(&e) => Some(("Nothing was changed".into(), false)),
        Err(e) => Some((format!("Not changed: {}", e.message()), true)),
    }
}

/// [`ask`], and what to say.
pub fn change(what: &str, fields: &[&str], good: &str) -> Note {
    note(ask(what, fields), good)
}

/// `--net WHAT FIELDS [PIPE]`, run elevated: the exit code.
pub fn command(args: &[String]) -> u32 {
    let (what, fields, pipe) = match args {
        [what, fields] => (what, fields, None),
        [what, fields, pipe] => (what, fields, Some(pipe)),
        _ => return ERROR_INVALID_PARAMETER,
    };
    let Some(fields) = unpack(fields) else {
        return ERROR_INVALID_PARAMETER;
    };
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    let done = match pipe {
        None => run(what, &fields),
        Some(pipe) => match answer(what, &fields) {
            Ok(text) => match elevated::answer(pipe, &text) {
                Ok(()) => Ok(()),
                Err(e) => return e.raw_os_error().unwrap_or(31) as u32,
            },
            Err(e) => Err(e),
        },
    };
    elevated::code_of(&done)
}

fn wrong() -> crow_win32::Error {
    match elevated::error_of(ERROR_INVALID_PARAMETER) {
        Err(e) => e,
        Ok(()) => crow_win32::Error::empty(),
    }
}

fn yes(s: &str) -> crow_win32::Result<bool> {
    match s {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(wrong()),
    }
}

/// How [`yes`] reads it.
pub fn said(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn number<T: std::str::FromStr>(s: &str) -> crow_win32::Result<T> {
    s.parse().map_err(|_| wrong())
}

/// The first wireless adapter.
fn wifi() -> crow_win32::Result<Wifi> {
    Wifi::open()?.ok_or_else(wrong)
}

fn servers(s: &str) -> crow_win32::Result<Vec<IpAddr>> {
    s.split(',')
        .filter(|a| !a.is_empty())
        .map(|a| a.parse().map_err(|_| wrong()))
        .collect()
}

fn run(what: &str, f: &[&str]) -> crow_win32::Result<()> {
    match (what, f) {
        ("category", [id, private]) => netlist::set_category(id, yes(private)?),
        ("network-name", [id, name]) => netlist::rename(id, name),
        ("device", [id, on]) => devices::set_enabled(id, yes(on)?).map(drop),
        ("adapter-off", [guid]) => {
            let id = netconfig::device(guid).ok_or_else(wrong)?;
            devices::set_enabled(&id, false).map(drop)
        }
        ("adapter-name", [guid, name]) => netconfig::rename(guid, name),
        ("address", [guid, v6]) => netconfig::set_address(guid, yes(v6)?, None),
        ("address", [guid, v6, address, net, gateway]) => {
            let v6 = yes(v6)?;
            let to = Fixed::parse(address, net, gateway, v6).map_err(|_| wrong())?;
            netconfig::set_address(guid, v6, Some(&to))
        }
        ("dns", [guid, four, six, private]) => {
            let private = match *private {
                "no" => Private::No,
                "known" => Private::Known,
                t if t.starts_with("https://") => Private::At(t.into()),
                _ => return Err(wrong()),
            };
            netconfig::set_dns(guid, false, &servers(four)?, &private)?;
            // IPv6 may be off for this adapter.
            let _ = netconfig::set_dns(guid, true, &servers(six)?, &private);
            Ok(())
        }
        ("mtu", [guid, n]) => netconfig::set_mtu(guid, number(n)?),
        ("reset", _) => netconfig::reset(),

        ("guard", [network, part, on]) => {
            let part = match *part {
                "firewall" => firewall::Part::Firewall,
                "closed" => firewall::Part::Closed,
                "tells" => firewall::Part::Tells,
                _ => return Err(wrong()),
            };
            firewall::set(number(network)?, part, yes(on)?)
        }
        ("group", [group, networks, on]) => firewall::set_group(group, number(networks)?, yes(on)?),
        ("rule", [key, "delete"]) => firewall::delete_rule(number(key)?),
        ("rule", [key, on]) => firewall::set_rule(number(key)?, yes(on)?),
        ("app", [key, network, on]) => firewall::set_app(key, number(network)?, yes(on)?),
        ("new-rule", [name, program, ports, udp, incoming, allow, networks]) => {
            firewall::add(&firewall::New {
                name: (*name).into(),
                program: (*program).into(),
                ports: (*ports).into(),
                udp: yes(udp)?,
                incoming: yes(incoming)?,
                allow: yes(allow)?,
                networks: number(networks)?,
            })
        }
        ("firewall-reset", _) => firewall::reset(),

        ("share", [name, path, write]) => shares::add(name, path, yes(write)?),
        ("unshare", [name]) => shares::remove(name),
        ("close-file", [id]) => shares::close_file(number(id)?),
        ("disconnect", [pc, user]) => shares::disconnect(pc, user),

        ("remote", [on]) => remote::allow(yes(on)?),
        ("remote-first", [on]) => remote::ask_first(yes(on)?),
        ("remote-port", [n]) => remote::set_port(number(n)?),
        ("remote-user", [name, may]) => remote::set_user(name, yes(may)?),

        ("wifi-auto", [name, on]) => wifi()?.set_auto(name, yes(on)?),
        ("wifi-metered", [name, on]) => wifi()?.set_metered(name, yes(on)?),
        ("wifi-place", [name, n]) => wifi()?.set_place(name, number(n)?),
        ("wifi-address", [name, to]) => {
            let to = match *to {
                "real" => Address::Real,
                "random" => Address::Random,
                "daily" => Address::Daily,
                _ => return Err(wrong()),
            };
            wifi()?.set_address(name, to)
        }
        _ => Err(wrong()),
    }
}

/// What only an administrator may read.
fn answer(what: &str, f: &[&str]) -> crow_win32::Result<String> {
    match (what, f) {
        ("people", _) => Ok(shares::pack(&shares::sessions()?, &shares::open_files()?)),
        ("wifi-password", [name]) => Ok(wifi()?.password(name)?.unwrap_or_default()),
        _ => Err(wrong()),
    }
}

/// "12 MB".
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut i = 0;
    let mut v = n;
    while v >= 1000.0 && i + 1 < units.len() {
        v /= 1024.0;
        i += 1;
    }
    match i {
        0 => format!("{n:.0} bytes"),
        _ if v < 10.0 => format!("{v:.1} {}", units[i]),
        _ => format!("{v:.0} {}", units[i]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_travel() {
        for f in [vec![""], vec!["a b", "\"& calc", "Büro"], vec!["", ""]] {
            let s = pack(&f);
            assert!(s == "-" || s.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(unpack(&s).unwrap(), f);
        }
        assert!(unpack("x").is_none() && unpack("€").is_none() && unpack("6").is_some());
    }

    /// Nothing here may reach Windows: what is asked is not known, or not complete.
    #[test]
    fn nonsense_is_refused() {
        let no = |a: &[&str]| {
            let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            assert_eq!(command(&a), ERROR_INVALID_PARAMETER, "{a:?}");
        };
        no(&[]);
        no(&["category"]);
        no(&["nothing", "-"]);
        no(&["guard", &pack(&["2", "sesame", "yes"])]);
        no(&["guard", &pack(&["2", "firewall", "maybe"])]);
        no(&["rule", &pack(&["x", "delete"])]);
        no(&["address", &pack(&["{x}", "no", "1.2.3.4 & calc", "24", ""])]);
        no(&["dns", &pack(&["{x}", "1.1.1.1", "", "http://x"])]);
        no(&["wifi-password", &pack(&["a", "b"]), r"\\.\pipe\x"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(bytes(0), "0 bytes");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(20 << 30), "20 GB");
    }
}
