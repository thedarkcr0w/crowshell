//! Settings > Network: every adapter, connected ones first, with its details (a click copies
//! one); who is asked for the addresses of websites; and what helps when the internet doesn't
//! work. Changing the DNS servers needs an administrator: this program runs itself elevated
//! for it (`--dns`).

use crow_win32::adapters::{self, Adapter, Kind};
use crow_win32::{Win, clipboard, elevated};

use crate::page::{Group, Note, Row, Source, Tone, Worker, button, choice};

const RENEW: usize = 1;
const FLUSH: usize = 2;
const WIFI: usize = 3;
const VPN: usize = 4;
/// Adapter `i`: its details, copying them, fact `f` of it, resolver `s` for it.
const DETAILS: usize = 100;
const COPY: usize = 200;
const FACT: usize = 1000;
const DNS: usize = 10_000;

/// Who answers for the addresses of websites: name, IPv4 and IPv6 servers.
const RESOLVERS: [(&str, [&str; 2], [&str; 2]); 3] = [
    (
        "Cloudflare",
        ["1.1.1.1", "1.0.0.1"],
        ["2606:4700:4700::1111", "2606:4700:4700::1001"],
    ),
    (
        "Google",
        ["8.8.8.8", "8.8.4.4"],
        ["2001:4860:4860::8888", "2001:4860:4860::8844"],
    ),
    (
        "Quad9",
        ["9.9.9.9", "149.112.112.112"],
        ["2620:fe::fe", "2620:fe::9"],
    ),
];

pub struct NetworkPage {
    list: Vec<Adapter>,
    /// The adapter whose details show, by name.
    open: Option<String>,
    worker: Worker<Note>,
    doing: Option<&'static str>,
}

fn joined<T: ToString>(v: &[T]) -> String {
    v.iter().map(T::to_string).collect::<Vec<_>>().join(", ")
}

fn facts(a: &Adapter) -> Vec<(&'static str, String)> {
    let mut f = vec![("Hardware", a.description.clone())];
    if let Some(s) = a.speed {
        f.push(("Link speed", adapters::speed_text(s)));
    }
    for (label, text) in [
        ("IPv4", joined(&a.ipv4)),
        ("IPv6", joined(&a.ipv6)),
        ("Gateway", joined(&a.gateways)),
        ("DNS servers", joined(&a.dns)),
        ("DNS suffix", a.dns_suffix.clone()),
        ("Physical address", a.mac.clone()),
    ] {
        if !text.is_empty() {
            f.push((label, text));
        }
    }
    f
}

fn details(a: &Adapter) -> String {
    let mut s = format!("{}\n", a.name);
    for (l, v) in facts(a) {
        s.push_str(&format!("{l}: {v}\n"));
    }
    s
}

/// The resolver an adapter asks, of [`RESOLVERS`].
fn resolver(a: &Adapter) -> Option<usize> {
    let asks = |s: &str| a.dns.iter().any(|d| d.to_string() == s);
    RESOLVERS.iter().position(|r| r.1.iter().any(|s| asks(s)))
}

impl NetworkPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            list: adapters::list(),
            open: None,
            worker: Worker::new(win),
            doing: None,
        }
    }

    fn run(&mut self, doing: &'static str, f: impl FnOnce() -> Note + Send + 'static) {
        self.doing = Some(doing);
        self.worker.then(move |r| r.send(f()));
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, a) in self.list.iter().enumerate() {
            let glyph = match a.kind {
                Kind::WiFi => '\u{E701}',
                Kind::Cellular => '\u{EC3B}',
                _ => '\u{E839}',
            };
            let open = self.open.as_ref() == Some(&a.name);
            let mut sub = if a.up { "Connected" } else { "Not connected" }.to_string();
            let mut more: Vec<String> = Vec::new();
            if a.up {
                more.extend(a.speed.map(adapters::speed_text));
                more.extend(a.ipv4.first().map(|i| i.to_string()));
            } else {
                more.push(a.description.clone());
            }
            for m in more {
                sub.push_str(&format!(" \u{B7} {m}"));
            }
            let tone = if a.up { Tone::Good } else { Tone::Plain };
            let label = if open { "Close" } else { "Details" };
            let mut buttons = vec![button(label, DETAILS + i)];
            if open {
                buttons.insert(0, button("Copy all", COPY + i));
            }
            rows.push(Row::new(glyph, &a.name, sub).tone(tone).with(buttons));
            if open {
                let lines = facts(a).into_iter().enumerate();
                rows.extend(lines.map(|(f, (l, v))| {
                    Row::pick(format!("{l}   \u{B7}   {v}"), false, FACT + 100 * i + f)
                }));
            }
        }
        rows
    }

    fn dns_rows(&self) -> Vec<Row> {
        let all = self.list.iter().enumerate();
        all.filter(|(_, a)| a.up && !a.gateways.is_empty())
            .map(|(i, a)| {
                let now = resolver(a);
                let id = DNS + 10 * i;
                let mut buttons = vec![choice("The router", now.is_none(), id)];
                buttons.extend(
                    RESOLVERS
                        .iter()
                        .enumerate()
                        .map(|(s, r)| choice(r.0, now == Some(s), id + 1 + s)),
                );
                Row::new('\u{E774}', &a.name, joined(&a.dns)).with(buttons)
            })
            .collect()
    }
}

impl Source for NetworkPage {
    fn refresh(&mut self) {
        self.list = adapters::list();
    }

    fn woke(&mut self) -> Note {
        let note = self.worker.take().pop()?;
        self.doing = None;
        self.refresh();
        note
    }

    fn groups(&mut self) -> Vec<Group> {
        let up = self.list.iter().filter(|a| a.up).count();
        let about = format!("{up} of {} adapters are connected.", self.list.len());
        let renew = Row::new(
            '\u{E72C}',
            "Get the addresses again",
            self.doing
                .unwrap_or("When the router was changed, or pages don't open at all"),
        );
        let flush = Row::new(
            '\u{E894}',
            "Forget websites' addresses",
            "When one website doesn't open, though others do",
        );
        let other = Row::new('\u{E701}', "Wi-Fi and VPN", "On pages of their own");
        vec![
            Group::new("", self.rows()).about(about),
            Group::new("Who knows the addresses of websites (DNS)", self.dns_rows()),
            Group::new(
                "When it doesn't work",
                vec![
                    renew.with(vec![button("Renew", RENEW)]),
                    flush.with(vec![button("Forget", FLUSH)]),
                ],
            ),
            Group::new(
                "More",
                vec![other.with(vec![button("Wi-Fi", WIFI), button("VPN & proxy", VPN)])],
            ),
        ]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let copy = |text: &str| {
            Some(match clipboard::set_text(win, text) {
                Ok(()) => ("Copied".into(), false),
                Err(e) => (format!("Can't copy: {}", e.message()), true),
            })
        };
        match id {
            RENEW => self.run("Asking the router\u{2026}", || {
                ipconfig("/renew", "The addresses are fresh")
            }),
            FLUSH => self.run("Forgetting\u{2026}", || {
                ipconfig("/flushdns", "They were forgotten")
            }),
            WIFI => crate::go(win, crate::SEC_WIFI),
            VPN => crate::go(win, crate::SEC_VPN),
            id if id >= DNS => {
                let (i, to) = ((id - DNS) / 10, (id - DNS) % 10);
                let index = self.list.get(i)?.index;
                self.run("Changing it\u{2026}", move || {
                    let done = elevated::this()
                        .and_then(|p| elevated::run(&p, &format!("--dns {index} {to}")))
                        .and_then(elevated::error_of);
                    match done {
                        Ok(()) => None,
                        Err(e) if elevated::cancelled(&e) => {
                            Some(("Nothing was changed".into(), false))
                        }
                        Err(e) => Some((format!("Not changed: {}", e.message()), true)),
                    }
                });
            }
            id if id >= FACT => {
                let a = self.list.get((id - FACT) / 100)?;
                return copy(&facts(a).get((id - FACT) % 100)?.1);
            }
            id if id >= COPY => return copy(&details(self.list.get(id - COPY)?)),
            id => {
                let name = self.list.get(id.checked_sub(DETAILS)?)?.name.clone();
                self.open = (self.open.as_ref() != Some(&name)).then_some(name);
            }
        }
        None
    }
}

fn ipconfig(what: &str, good: &str) -> Note {
    Some(
        match elevated::quietly(&elevated::system32("ipconfig.exe"), what) {
            Ok(0) => (good.into(), false),
            Ok(n) => (format!("It didn't work (error {n})"), true),
            Err(e) => (format!("It didn't work: {}", e.message()), true),
        },
    )
}

/// What `netsh` is told, for the adapter `index` to ask resolver `to` (0: the router, else one
/// of [`RESOLVERS`]).
/// <https://learn.microsoft.com/en-us/windows-server/networking/technologies/netsh/netsh-interface-ipv4>
fn netsh(index: u32, to: usize) -> Option<Vec<String>> {
    let mut v = Vec::new();
    let servers = match to {
        0 => None,
        n => Some(RESOLVERS.get(n - 1)?),
    };
    for (kind, list) in [
        ("ipv4", servers.map(|s| s.1)),
        ("ipv6", servers.map(|s| s.2)),
    ] {
        let Some([first, second]) = list else {
            v.push(format!(
                "interface {kind} set dnsservers name={index} source=dhcp"
            ));
            continue;
        };
        v.push(format!(
            "interface {kind} set dnsservers name={index} source=static address={first} \
             validate=no"
        ));
        v.push(format!(
            "interface {kind} add dnsservers name={index} address={second} index=2 validate=no"
        ));
    }
    Some(v)
}

/// `--dns INDEX RESOLVER`, run elevated: the exit code.
pub fn dns_command(index: &str, to: &str) -> u32 {
    let commands = match (index.parse(), to.parse()) {
        (Ok(index), Ok(to)) => netsh(index, to),
        _ => None,
    };
    let Some(commands) = commands else {
        return 87; // ERROR_INVALID_PARAMETER
    };
    for (n, c) in commands.iter().enumerate() {
        match elevated::quietly(&elevated::system32("netsh.exe"), c) {
            Ok(0) => {}
            // IPv6 may be off for this adapter.
            _ if n > 0 => {}
            Ok(_) => return 31, // ERROR_GEN_FAILURE
            Err(e) => return elevated::code_of(&Err(e)),
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_netsh_numbers_only() {
        let router = netsh(12, 0).unwrap();
        assert_eq!(router.len(), 2);
        assert!(router[0].ends_with("name=12 source=dhcp"));
        let quad9 = netsh(12, 3).unwrap();
        assert_eq!(quad9.len(), 4);
        assert!(quad9[0].contains("address=9.9.9.9 "));
        assert_eq!(netsh(12, 4), None);
        assert_eq!(dns_command("x & calc", "1"), 87);
        for (_, v4, v6) in RESOLVERS {
            assert!(v4.iter().all(|s| s.parse::<std::net::Ipv4Addr>().is_ok()));
            assert!(v6.iter().all(|s| s.parse::<std::net::Ipv6Addr>().is_ok()));
        }
    }
}
