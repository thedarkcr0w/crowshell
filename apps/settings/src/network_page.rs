//! Settings > Network: whether the internet is reached, and the network it is reached by;
//! every adapter, connected ones first, with its details (a click copies one) and how it is
//! set up; who is asked for the addresses of websites; radios and the hotspot; what went
//! through; and what helps when the internet doesn't work. What needs an administrator is
//! done by this program run elevated (`net_admin`).

use std::net::{IpAddr, ToSocketAddrs};

use crow_win32::adapters::{self, Adapter, Kind};
use crow_win32::hotspot::{self, Hotspot, Waves};
use crow_win32::netconfig::{self, Dns, Fixed, Off, Private};
use crow_win32::netlist::{self, Category, Network, Reach, Usage};
use crow_win32::services::{self, State as Service};
use crow_win32::{Win, clipboard, elevated};

use crate::net_admin::{self, bytes, said};
use crate::page::{
    Armed, Button, Form, Group, Note, Row, Source, Tone, Typed, Worker, asks, button, choice,
    primary,
};

const RENEW: usize = 1;
const FLUSH: usize = 2;
const WIFI: usize = 3;
const VPN: usize = 4;
const SIGN_IN: usize = 5;
const LOOK: usize = 6;
const RESET: usize = 7;
const AIRPLANE: usize = 8;
const HOTSPOT: usize = 9;
const HOTSPOT_LOOK: usize = 10;
const HOTSPOT_EDIT: usize = 11;
/// What is edited now: give up, do it.
const CANCEL: usize = 12;
const SAVE: usize = 13;
/// Of the adapter whose details show.
const BY_ROUTER_4: usize = 14;
const BY_ROUTER_6: usize = 15;
const BY_HAND_4: usize = 16;
const BY_HAND_6: usize = 17;
const DNS_EDIT: usize = 18;
const NAME_EDIT: usize = 19;
const MTU_EDIT: usize = 20;
const TURN_OFF: usize = 21;
const FIREWALL: usize = 22;
const SHARING: usize = 23;
/// The text boxes.
const BOX: usize = 30;
/// Adapter `i`: its details, copying them, fact `f` of it, resolver `s` for it, whether it is
/// asked privately.
const DETAILS: usize = 100;
const COPY: usize = 200;
/// Turning on adapter `i` of those that are off.
const TURN_ON: usize = 300;
/// Network `i` is public (`+ 0`) or private (`+ 1`).
const CATEGORY: usize = 400;
const FACT: usize = 1000;
const DNS: usize = 10_000;
const PRIVATELY: usize = 20_000;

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

/// What is being typed. The boxes are [`Form`]'s first ones, in order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Editing {
    Nothing,
    /// Address, mask, router; IPv6's?
    Address(bool),
    /// Servers, and the address they are asked at over HTTPS.
    Dns,
    Name,
    Mtu,
    /// Name, password.
    Hotspot,
}

impl Editing {
    fn boxes(self) -> usize {
        match self {
            Editing::Nothing => 0,
            Editing::Address(_) => 3,
            Editing::Dns | Editing::Hotspot => 2,
            Editing::Name | Editing::Mtu => 1,
        }
    }
}

/// What the worker read.
#[derive(Default)]
struct State {
    networks: Vec<Network>,
    reach: Option<Reach>,
    metered: Option<bool>,
    off: Vec<Off>,
    /// The DNS servers typed in, IPv4's and IPv6's, of each adapter by its GUID.
    dns: Vec<(String, Dns, Dns)>,
    usage: Vec<Usage>,
    radios: Vec<Waves>,
    /// Windows' service for the hotspot.
    hotspot: Option<Service>,
}

enum Msg {
    Read(Box<State>),
    Hotspot(Result<Hotspot, String>),
    Note(Note),
}

pub struct NetworkPage {
    list: Vec<Adapter>,
    state: State,
    hotspot: Option<Result<Hotspot, String>>,
    /// The adapter whose details show, by name.
    open: Option<String>,
    editing: Editing,
    form: Form<3>,
    armed: Armed,
    worker: Worker<Msg>,
    doing: Option<&'static str>,
    /// The radios that the switch turned off.
    silenced: Vec<&'static str>,
}

fn joined<T: ToString>(v: &[T]) -> String {
    v.iter().map(T::to_string).collect::<Vec<_>>().join(", ")
}

fn facts(a: &Adapter) -> Vec<(&'static str, String)> {
    let mut f = vec![("Hardware", a.description.clone())];
    if let Some(s) = a.speed {
        f.push(("Link speed", adapters::speed_text(s)));
    }
    if a.sent + a.received > 0 {
        let text = format!("{} and {}", bytes(a.sent), bytes(a.received));
        f.push(("Sent and received", text));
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

fn read() -> State {
    let of = |a: Adapter| {
        let dns = |v6| netconfig::dns(&a.guid, v6).unwrap_or_default();
        (dns(false), dns(true), a.guid)
    };
    let service = services::list().ok().and_then(|all| {
        let s = all.into_iter().find(|s| s.name == "icssvc")?;
        Some(s.state)
    });
    State {
        networks: netlist::connected().unwrap_or_default(),
        reach: Some(netlist::reach()),
        metered: netlist::metered(),
        off: netconfig::turned_off(),
        dns: adapters::list()
            .into_iter()
            .map(of)
            .map(|(four, six, guid)| (guid, four, six))
            .collect(),
        usage: netlist::usage(30).unwrap_or_default(),
        radios: hotspot::all_radios().unwrap_or_default(),
        hotspot: service,
    }
}

/// "3 hours", from a time as Windows counts it.
fn since(t: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let then = (t / 10_000_000).saturating_sub(11_644_473_600);
    crate::uptime_text(now.saturating_sub(then) * 1000)
}

/// What is wrong, from what was tried: whether an adapter with a router is connected, and
/// whether the router, the internet and the names of websites answered.
fn verdict(router: Option<bool>, internet: bool, names: bool) -> (&'static str, bool) {
    match (router, internet, names) {
        (None, false, _) => (
            "Nothing is connected: check the cable, or join a Wi-Fi network",
            true,
        ),
        (_, _, true) => ("The internet is there, and websites are found", false),
        (_, true, false) => (
            "The internet is there, but websites aren't found: try other DNS servers above",
            true,
        ),
        (Some(true), false, false) => (
            "The router answers, but the internet doesn't: start the router again, or wait",
            true,
        ),
        (_, false, false) => (
            "The router doesn't answer: check the cable, or start it again",
            true,
        ),
    }
}

fn look() -> Note {
    let ping =
        |ip: std::net::Ipv4Addr| (0..2).any(|_| crow_win32::hw::net::ping(ip, 1200).is_some());
    let list = adapters::list();
    let routers: Vec<_> = list
        .iter()
        .filter(|a| a.up)
        .flat_map(|a| &a.gateways)
        .collect();
    let router = match routers.is_empty() {
        true => None,
        false => Some(routers.iter().any(|g| match g {
            IpAddr::V4(g) => ping(*g),
            IpAddr::V6(_) => false,
        })),
    };
    let internet = ping([1, 1, 1, 1].into()) || ping([8, 8, 8, 8].into());
    // What Windows itself asks for to see whether the internet is there.
    let names = ("www.msftconnecttest.com", 80)
        .to_socket_addrs()
        .is_ok_and(|mut a| a.next().is_some());
    let (text, bad) = verdict(router, internet, names);
    Some((text.into(), bad))
}

impl NetworkPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            list: adapters::list(),
            state: State::default(),
            hotspot: None,
            open: None,
            editing: Editing::Nothing,
            form: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
            doing: None,
            silenced: Vec::new(),
        };
        p.worker.run(|r| r.send(Msg::Read(Box::new(read()))));
        // For snapshots: the first adapter's details, its address being typed.
        if win.is_none() && std::env::var_os("CROWSHELL_SNAPSHOT_NETWORK_DEMO").is_some() {
            p.open = p.list.first().map(|a| a.name.clone());
            p.edit(Editing::Address(false));
        }
        p
    }

    /// Runs `f`, then reads everything again.
    fn run(&mut self, doing: &'static str, f: impl FnOnce() -> Note + Send + 'static) {
        self.doing = Some(doing);
        self.worker.then(move |r| {
            let note = f();
            r.send(Msg::Read(Box::new(read())));
            r.send(Msg::Note(note));
        });
    }

    /// Changes something as an administrator.
    fn change(&mut self, what: &'static str, fields: Vec<String>, good: &'static str) {
        self.run("Changing it\u{2026}", move || {
            let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            net_admin::change(what, &fields, good)
        });
    }

    fn opened(&self) -> Option<&Adapter> {
        let name = self.open.as_ref()?;
        self.list.iter().find(|a| &a.name == name)
    }

    fn dns_of(&self, a: &Adapter) -> Option<(&Dns, &Dns)> {
        let d = self.state.dns.iter().find(|d| d.0 == a.guid)?;
        Some((&d.1, &d.2))
    }

    /// What was typed in for an adapter: its DNS servers, and how they are asked.
    fn typed_dns(&self, a: &Adapter) -> (String, Private) {
        let Some((four, six)) = self.dns_of(a) else {
            return Default::default();
        };
        let all: Vec<IpAddr> = four.servers.iter().chain(&six.servers).copied().collect();
        let private = match four.servers.is_empty() {
            true => six.private.clone(),
            false => four.private.clone(),
        };
        (joined(&all), private)
    }

    fn edit(&mut self, what: Editing) {
        self.form.clear();
        self.editing = what;
        self.form.focus = (what != Editing::Nothing).then_some(0);
        let mut text: Vec<String> = Vec::new();
        let opened = self.opened();
        match what {
            Editing::Nothing => {}
            Editing::Address(v6) => {
                // What it has now is what is changed, whoever gave it.
                let now = opened.and_then(|a| {
                    let mut all = a.addresses.iter();
                    let own = |ip: &IpAddr| ip.to_string().starts_with("fe80");
                    all.find(|x| x.0.is_ipv6() == v6 && !own(&x.0))
                });
                if let Some((ip, bits, _)) = now {
                    text = vec![ip.to_string(), bits.to_string()];
                    let gateway = opened.and_then(|a| {
                        let mut all = a.gateways.iter();
                        all.find(|g| g.is_ipv6() == v6).map(IpAddr::to_string)
                    });
                    text.extend(gateway);
                }
            }
            Editing::Dns => {
                let (servers, private) = opened.map(|a| self.typed_dns(a)).unwrap_or_default();
                text = vec![servers];
                if let Private::At(t) = private {
                    text.push(t);
                }
            }
            Editing::Name => text.extend(opened.map(|a| a.name.clone())),
            Editing::Mtu => text.extend(opened.map(|a| a.mtu.to_string())),
            Editing::Hotspot => {
                if let Some(Ok(h)) = &self.hotspot {
                    text = vec![h.name.clone(), h.password.clone()];
                }
            }
        }
        for (b, t) in self.form.text.iter_mut().zip(text) {
            b.0 = t;
        }
    }

    fn save(&mut self) -> Note {
        let get = |i: usize| self.form.get(i).trim().to_string();
        let (a, b, c) = (get(0), get(1), get(2));
        let bad = |m: String| Some((m, true));
        if self.editing == Editing::Hotspot {
            if let Err(m) = hotspot::check(&a, &b) {
                return bad(m);
            }
            self.edit(Editing::Nothing);
            self.hotspot(move || hotspot::set(&a, &b));
            return None;
        }
        let adapter = self.opened()?;
        let guid = adapter.guid.clone();
        match self.editing {
            Editing::Address(v6) => {
                if let Err(m) = Fixed::parse(&a, &b, &c, v6) {
                    return bad(m);
                }
                let fields = vec![guid, said(v6).into(), a, b, c];
                self.change("address", fields, "It has that address now");
            }
            Editing::Dns => {
                let (four, six) = match netconfig::parse_servers(&a) {
                    Ok(s) => s,
                    Err(m) => return bad(m),
                };
                let private = match b.as_str() {
                    "" => "no".to_string(),
                    t if t.starts_with("https://") => t.into(),
                    _ => return bad("That address begins with https://".into()),
                };
                let list = |v: &[IpAddr]| joined(v).replace(' ', "");
                let fields = vec![guid, list(&four), list(&six), private];
                self.change("dns", fields, "");
            }
            Editing::Name => {
                if !netconfig::good_name(&a) {
                    return bad("It can't have that name".into());
                }
                if a != adapter.name {
                    self.open = Some(a.clone());
                    self.change("adapter-name", vec![guid, a], "");
                }
            }
            Editing::Mtu => match a.parse::<u32>() {
                Ok(576..=9216) => self.change("mtu", vec![guid, a], ""),
                _ => return bad("It is a number from 576 to 9216, mostly 1500".into()),
            },
            Editing::Nothing | Editing::Hotspot => {}
        }
        self.edit(Editing::Nothing);
        None
    }

    /// Does something to the hotspot, then looks at it.
    fn hotspot(&mut self, f: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.doing = Some("A moment\u{2026}");
        self.worker.then(move |r| {
            let done = f();
            r.send(Msg::Hotspot(hotspot::read()));
            r.send(Msg::Note(done.err().map(|e| (e, true))));
        });
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Read(s) => {
                    self.state = *s;
                    self.list = adapters::list();
                }
                Msg::Hotspot(h) => self.hotspot = Some(h),
                Msg::Note(n) => {
                    self.doing = None;
                    note = n.or(note);
                }
            }
        }
        note
    }

    // --- Rows ---------------------------------------------------------------------------------

    fn internet_rows(&self) -> Vec<Row> {
        let (text, tone) = match self.state.reach {
            None => ("Looking\u{2026}", Tone::Plain),
            Some(Reach::Internet) => ("Connected", Tone::Good),
            Some(Reach::SignIn) => (
                "The network wants you to sign in on a page of its own",
                Tone::Warning,
            ),
            Some(Reach::Local) => (
                "The network is there, the internet behind it isn't",
                Tone::Warning,
            ),
            Some(Reach::Nothing) => ("This PC is connected to nothing", Tone::Danger),
        };
        let mut row = Row::new('\u{E774}', "Internet", text).tone(tone);
        if self.state.metered == Some(true) {
            row.sub.push_str(" \u{B7} metered, so programs hold back");
        }
        if self.state.reach == Some(Reach::SignIn) {
            row = row.with(vec![primary("Sign in", SIGN_IN)]);
        }
        let mut rows = vec![row];
        for (i, n) in self.state.networks.iter().enumerate() {
            let sub = match n.category {
                Category::Public => "Public: one you share with strangers",
                Category::Private => "Private: your own, such as at home",
                Category::Domain => "Your organization's",
            };
            let mut row = Row::new('\u{E968}', &n.name, sub);
            if let Some(t) = n.since {
                row.sub.push_str(&format!(" \u{B7} for {}", since(t)));
            }
            if n.category != Category::Domain {
                let private = n.category == Category::Private;
                let id = CATEGORY + 2 * i;
                row = row.with(vec![
                    choice("Public", !private, id),
                    choice("Private", private, id + 1),
                ]);
            }
            rows.push(row);
        }
        rows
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
                rows.extend(self.setup_rows(a));
            }
        }
        for (i, o) in self.state.off.iter().enumerate() {
            let row = Row::new('\u{E839}', &o.name, "Turned off");
            rows.push(row.with(vec![button("Turn on", TURN_ON + i)]));
        }
        rows
    }

    fn end(&self) -> Vec<Button> {
        vec![button("Cancel", CANCEL), primary("Save", SAVE)]
    }

    /// The text boxes of what is being edited: title, what it is about, hint, width.
    fn boxes(&self, lines: &[(char, &str, &str, &str)]) -> Vec<Row> {
        let mut rows: Vec<Row> = lines
            .iter()
            .enumerate()
            .map(|(i, (glyph, title, sub, hint))| {
                Row::new(*glyph, *title, *sub).field(self.form.field(i, hint, BOX + i, 260.0))
            })
            .collect();
        if let Some(last) = rows.last_mut() {
            last.buttons = self.end();
        }
        rows
    }

    /// How an adapter is set up.
    fn setup_rows(&self, a: &Adapter) -> Vec<Row> {
        let mut rows = Vec::new();
        for v6 in [false, true] {
            if v6 && a.index6 == 0 || !v6 && a.index == 0 {
                continue;
            }
            let v = if v6 { 6 } else { 4 };
            let typed = a.typed(v6);
            let by_hand = !typed.is_empty() && (v6 || !a.dhcp);
            let sub = match typed.first() {
                Some((ip, bits)) if by_hand => format!("{ip}/{bits}, set by hand"),
                _ => "The router gives it".into(),
            };
            let editing = self.editing == Editing::Address(v6);
            let (router, hand) = match v6 {
                false => (BY_ROUTER_4, BY_HAND_4),
                true => (BY_ROUTER_6, BY_HAND_6),
            };
            let title = format!("IPv{v} address");
            rows.push(Row::new('\u{E8EC}', title, sub).with(vec![
                choice("Automatic", !by_hand && !editing, router),
                choice("By hand", by_hand || editing, hand),
            ]));
            if editing {
                let (mask, sub, hint, router) = match v6 {
                    false => (
                        "Network mask",
                        "Or its number, such as 24",
                        "255.255.255.0",
                        "192.168.1.1",
                    ),
                    true => ("Network's part", "How many bits of it", "64", "fe80::1"),
                };
                let example = if v6 { "2001:db8::5" } else { "192.168.1.50" };
                rows.extend(self.boxes(&[
                    ('\u{E8AC}', "Address", "No other PC may have it", example),
                    ('\u{E8AC}', mask, sub, hint),
                    ('\u{E8AC}', "Router", "The gateway to the internet", router),
                ]));
            }
        }
        match self.editing {
            Editing::Dns => rows.extend(self.boxes(&[
                (
                    '\u{E774}',
                    "DNS servers",
                    "Their addresses, the first one first",
                    "1.1.1.1, 1.0.0.1",
                ),
                (
                    '\u{E72E}',
                    "Asked over HTTPS at",
                    "Where the servers say so; empty for plain DNS",
                    "https://dns.example/dns-query",
                ),
            ])),
            _ => {
                let (servers, private) = self.typed_dns(a);
                let sub = match (servers.is_empty(), private) {
                    (true, _) => "The router says which".to_string(),
                    (false, Private::No) => servers,
                    (false, _) => format!("{servers} \u{B7} over HTTPS"),
                };
                let row = Row::new('\u{E774}', "Other DNS servers", sub);
                rows.push(row.with(vec![button("Type them", DNS_EDIT)]));
            }
        }
        match self.editing {
            Editing::Name => {
                rows.extend(self.boxes(&[('\u{E8AC}', "Name", "As it is called here", "")]));
            }
            _ => {
                let row = Row::new('\u{E8AC}', "Name", a.name.clone());
                rows.push(row.with(vec![button("Rename", NAME_EDIT)]));
            }
        }
        match self.editing {
            Editing::Mtu => rows.extend(self.boxes(&[(
                '\u{E7B8}',
                "Largest packet (MTU)",
                "1500, unless your provider says otherwise",
                "1500",
            )])),
            _ if a.index != 0 && a.mtu < 65536 => {
                let sub = format!("{} bytes", a.mtu);
                let row = Row::new('\u{E7B8}', "Largest packet (MTU)", sub);
                rows.push(row.with(vec![button("Change", MTU_EDIT)]));
            }
            _ => {}
        }
        let off = Row::new(
            '\u{E7E8}',
            "Turn it off",
            "It stays off until you turn it on again",
        );
        rows.push(off.with(vec![self.armed.button("Turn off", TURN_OFF)]));
        rows
    }

    fn dns_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, a) in self.list.iter().enumerate() {
            if !a.up || a.gateways.is_empty() {
                continue;
            }
            let now = resolver(a);
            let (typed, private) = self.typed_dns(a);
            let id = DNS + 10 * i;
            let mut buttons = vec![choice("The router", now.is_none() && typed.is_empty(), id)];
            buttons.extend(
                RESOLVERS
                    .iter()
                    .enumerate()
                    .map(|(s, r)| choice(r.0, now == Some(s), id + 1 + s)),
            );
            rows.push(Row::new('\u{E774}', &a.name, joined(&a.dns)).with(buttons));
            if !typed.is_empty() {
                let row = Row::new(
                    '\u{E72E}',
                    "Asked privately",
                    "Over HTTPS: nobody on the way sees which websites you look for",
                );
                rows.push(row.switched(private != Private::No, PRIVATELY + i));
            }
        }
        rows
    }

    /// Sets an adapter's DNS servers to resolver `to` (0: the router's).
    fn set_dns(&mut self, i: usize, to: usize) -> Option<()> {
        let a = self.list.get(i)?;
        let (four, six) = match to.checked_sub(1) {
            None => (String::new(), String::new()),
            Some(r) => {
                let r = RESOLVERS.get(r)?;
                (r.1.join(","), r.2.join(","))
            }
        };
        // Whoever asked privately goes on doing so: all of these can.
        let private = match (to, self.typed_dns(a).1) {
            (0, _) | (_, Private::No) => "no",
            _ => "known",
        };
        let fields = vec![a.guid.clone(), four, six, private.into()];
        self.change("dns", fields, "");
        Some(())
    }

    /// Asks an adapter's servers privately, or no longer.
    fn set_private(&mut self, i: usize) -> Option<()> {
        let a = self.list.get(i)?;
        let (four, six) = self.dns_of(a)?;
        let list = |d: &Dns| joined(&d.servers).replace(' ', "");
        let to = match self.typed_dns(a).1 {
            Private::No => "known",
            _ => "no",
        };
        let fields = vec![a.guid.clone(), list(four), list(six), to.into()];
        self.change("dns", fields, "");
        Some(())
    }

    fn air_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let radios = &self.state.radios;
        if !radios.is_empty() {
            let each: Vec<String> = radios
                .iter()
                .map(|w| format!("{} is {}", w.name, if w.on { "on" } else { "off" }))
                .collect();
            let sub = format!("No radio at all. {}", each.join(", "));
            let on = radios.iter().all(|w| !w.on);
            rows.push(Row::new('\u{E709}', "Airplane mode", sub).switched(on, AIRPLANE));
        }
        rows.extend(self.hotspot_rows());
        rows
    }

    fn hotspot_rows(&self) -> Vec<Row> {
        let row = |sub: &str| Row::new('\u{E701}', "Mobile hotspot", sub);
        let Some(h) = &self.hotspot else {
            let Some(service) = self.state.hotspot else {
                return Vec::new();
            };
            let sub = match service {
                Service::Running => "Other devices get to the internet through this PC",
                _ => "Off \u{B7} other devices can get to the internet through this PC",
            };
            return vec![row(sub).with(vec![button("Set up", HOTSPOT_LOOK)])];
        };
        let h = match h {
            Ok(h) => h,
            Err(e) => {
                let r = row(e).tone(Tone::Warning);
                return vec![r.with(vec![button("Look again", HOTSPOT_LOOK)])];
            }
        };
        if self.editing == Editing::Hotspot {
            return self.boxes(&[
                ('\u{E701}', "Hotspot's name", "What others see", "Name"),
                ('\u{E8D7}', "Password", "To join it", "8 to 63 characters"),
            ]);
        }
        let sub = match h.on {
            true => format!(
                "\u{201C}{}\u{201D}, password {} \u{B7} {} of {} devices",
                h.name, h.password, h.clients, h.most
            ),
            false => format!("Off \u{B7} its name is \u{201C}{}\u{201D}", h.name),
        };
        let tone = if h.on { Tone::Good } else { Tone::Plain };
        vec![
            row(&sub)
                .tone(tone)
                .with(vec![button("Name and password", HOTSPOT_EDIT)])
                .switched(h.on, HOTSPOT),
        ]
    }

    fn usage_rows(&self) -> Vec<Row> {
        let top = self.state.usage.iter().take(6);
        top.map(|u| {
            let sub = format!(
                "{} received \u{B7} {} sent",
                bytes(u.received),
                bytes(u.sent)
            );
            Row::new('\u{E9D2}', &u.network, sub)
        })
        .collect()
    }
}

impl Source for NetworkPage {
    fn refresh(&mut self) {
        self.list = adapters::list();
        self.worker.run(|r| r.send(Msg::Read(Box::new(read()))));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn busy(&self) -> bool {
        self.doing.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        let up = self.list.iter().filter(|a| a.up).count();
        let about = format!("{up} of {} adapters are connected.", self.list.len());
        let look = Row::new(
            '\u{E721}',
            "Find what is wrong",
            self.doing
                .unwrap_or("Tries the router, the internet and websites, one after the other"),
        );
        let renew = Row::new(
            '\u{E72C}',
            "Get the addresses again",
            "When the router was changed, or pages don't open at all",
        );
        let flush = Row::new(
            '\u{E894}',
            "Forget websites' addresses",
            "When one website doesn't open, though others do",
        );
        let reset = Row::new(
            '\u{E777}',
            "Reset Windows' network",
            asks("Without addresses set by hand, or what programs put into it. Needs a restart"),
        );
        let other = Row::new('\u{E701}', "Wi-Fi and VPN", "On pages of their own");
        let guard = Row::new(
            '\u{E72E}',
            "Firewall and sharing",
            "What others on the network may reach",
        );
        let mut groups = vec![
            Group::new("", self.internet_rows()),
            Group::new("Adapters", self.rows()).about(about).asks(),
            Group::new("Who knows the addresses of websites (DNS)", self.dns_rows()).asks(),
        ];
        let air = self.air_rows();
        if !air.is_empty() {
            groups.push(Group::new("On the air", air));
        }
        groups.push(Group::new(
            "When it doesn't work",
            vec![
                look.with(vec![primary("Look", LOOK)]),
                renew.with(vec![button("Renew", RENEW)]),
                flush.with(vec![button("Forget", FLUSH)]),
                reset.with(vec![self.armed.button("Reset", RESET)]),
            ],
        ));
        let usage = self.usage_rows();
        if !usage.is_empty() {
            groups.push(Group::new("What went through in the last 30 days", usage));
        }
        groups.push(Group::new(
            "More",
            vec![
                other.with(vec![button("Wi-Fi", WIFI), button("VPN & proxy", VPN)]),
                guard.with(vec![
                    button("Firewall", FIREWALL),
                    button("Sharing", SHARING),
                ]),
            ],
        ));
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        let copy = |text: &str| {
            Some(match clipboard::set_text(win, text) {
                Ok(()) => ("Copied".into(), false),
                Err(e) => (format!("Can't copy: {}", e.message()), true),
            })
        };
        let guid = self.opened().map(|a| a.guid.clone());
        match id {
            RENEW => self.run("Asking the router\u{2026}", || {
                ipconfig("/renew", "The addresses are fresh")
            }),
            FLUSH => self.run("Forgetting\u{2026}", || {
                ipconfig("/flushdns", "They were forgotten")
            }),
            LOOK => self.run("Looking\u{2026}", look),
            RESET => {
                if self.armed.click(id, win) {
                    self.change("reset", vec![], "Done: restart the PC to finish it");
                }
            }
            WIFI => crate::go(win, crate::SEC_WIFI),
            VPN => crate::go(win, crate::SEC_VPN),
            FIREWALL => crate::go(win, crate::SEC_FIREWALL),
            SHARING => crate::go(win, crate::SEC_SHARING),
            SIGN_IN => {
                let e = crow_win32::shell::open("http://www.msftconnecttest.com/redirect").err()?;
                return Some((format!("Can't open it: {}", e.message()), true));
            }
            AIRPLANE => {
                let radios = &self.state.radios;
                let quiet = radios.iter().any(|w| w.on);
                // Those that were off before stay off afterwards.
                let which = match quiet {
                    true => Vec::new(),
                    false => std::mem::take(&mut self.silenced),
                };
                if quiet {
                    self.silenced = radios.iter().filter(|w| w.on).map(|w| w.name).collect();
                }
                self.run("A moment\u{2026}", move || {
                    let e = hotspot::turn_radios(!quiet, &which).err()?;
                    Some((e.message(), true))
                });
            }
            HOTSPOT_LOOK => self.hotspot(|| Ok(())),
            HOTSPOT => {
                let on = matches!(&self.hotspot, Some(Ok(h)) if h.on);
                self.hotspot(move || hotspot::turn(!on));
            }
            HOTSPOT_EDIT => self.edit(Editing::Hotspot),
            CANCEL => self.edit(Editing::Nothing),
            SAVE => return self.save(),
            BY_HAND_4 => self.edit(Editing::Address(false)),
            BY_HAND_6 => self.edit(Editing::Address(true)),
            BY_ROUTER_4 | BY_ROUTER_6 => {
                let v6 = id == BY_ROUTER_6;
                self.edit(Editing::Nothing);
                let a = self.opened()?;
                // Where it is so already, there is nothing to ask an administrator for.
                if !a.typed(v6).is_empty() && (v6 || !a.dhcp) {
                    let good = "The router gives it its address again";
                    self.change("address", vec![guid?, said(v6).into()], good);
                }
            }
            DNS_EDIT => self.edit(Editing::Dns),
            NAME_EDIT => self.edit(Editing::Name),
            MTU_EDIT => self.edit(Editing::Mtu),
            TURN_OFF => {
                if self.armed.click(id, win) {
                    self.open = None;
                    self.change("adapter-off", vec![guid?], "");
                }
            }
            id if id >= PRIVATELY => {
                self.set_private(id - PRIVATELY);
            }
            id if id >= DNS => {
                self.set_dns((id - DNS) / 10, (id - DNS) % 10);
            }
            id if id >= FACT => {
                let a = self.list.get((id - FACT) / 100)?;
                return copy(&facts(a).get((id - FACT) % 100)?.1);
            }
            id if id >= CATEGORY => {
                let (i, private) = ((id - CATEGORY) / 2, (id - CATEGORY) % 2 == 1);
                let n = self.state.networks.get(i)?;
                if private != (n.category == Category::Private) {
                    let fields = vec![n.id.clone(), said(private).into()];
                    self.change("category", fields, "");
                }
            }
            id if id >= TURN_ON => {
                let device = self.state.off.get(id - TURN_ON)?.device.clone();
                self.change("device", vec![device, "yes".into()], "");
            }
            id if id >= COPY => return copy(&details(self.list.get(id - COPY)?)),
            id if id >= DETAILS => {
                let name = self.list.get(id - DETAILS)?.name.clone();
                self.edit(Editing::Nothing);
                self.open = (self.open.as_ref() != Some(&name)).then_some(name);
            }
            id => {
                let i = id.checked_sub(BOX)?;
                self.form.focus = (i < self.editing.boxes()).then_some(i);
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Changed => {
                // Tab stays among the boxes that show.
                let n = self.editing.boxes();
                self.form.focus = self.form.focus.map(|i| if i < n { i } else { 0 });
                Some(None)
            }
            Typed::Done => Some(self.save()),
            Typed::Left => {
                self.edit(Editing::Nothing);
                Some(None)
            }
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolvers_have_addresses() {
        for (_, v4, v6) in RESOLVERS {
            assert!(v4.iter().all(|s| s.parse::<std::net::Ipv4Addr>().is_ok()));
            assert!(v6.iter().all(|s| s.parse::<std::net::Ipv6Addr>().is_ok()));
        }
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(verdict(None, false, false).0.contains("cable"));
        assert!(!verdict(Some(true), true, true).1);
        // Some networks let no pings through.
        assert!(!verdict(Some(false), false, true).1);
        assert!(verdict(Some(true), true, false).0.contains("DNS"));
        assert!(
            verdict(Some(true), false, false)
                .0
                .starts_with("The router answers")
        );
        assert!(
            verdict(Some(false), false, false)
                .0
                .contains("doesn't answer")
        );
    }
}
