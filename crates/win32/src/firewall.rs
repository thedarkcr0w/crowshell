//! Windows' firewall: whether it is on, which apps it lets in, its rules, and changing them
//! (administrators only). Blocks: worker threads with a COM apartment.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netfw/nn-netfw-inetfwpolicy2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netfw/nn-netfw-inetfwrule>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netfw/nf-netfw-inetfwpolicy2-enablerulegroup>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netfw/nn-netfw-inetfwproducts>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shloadindirectstring>

use std::collections::HashMap;

use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwProducts, INetFwRule, INetFwRule3, INetFwRules, NET_FW_ACTION_ALLOW,
    NET_FW_ACTION_BLOCK, NET_FW_IP_PROTOCOL_ANY, NET_FW_IP_PROTOCOL_TCP, NET_FW_IP_PROTOCOL_UDP,
    NET_FW_MODIFY_STATE_OK, NET_FW_PROFILE_TYPE2, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
    NetFwPolicy2, NetFwProducts, NetFwRule,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDispatch};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::{BSTR, Interface, PCWSTR};

/// The kinds of networks a rule holds on, as bits of a mask.
pub const DOMAIN: i32 = 1;
pub const PRIVATE: i32 = 2;
pub const PUBLIC: i32 = 4;
const EVERY: i32 = DOMAIN | PRIVATE | PUBLIC;

/// Groups of Windows' own rules.
pub const GROUP_DISCOVERY: &str = "@FirewallAPI.dll,-32752";
pub const GROUP_FILES: &str = "@FirewallAPI.dll,-28502";
pub const GROUP_DESKTOP: &str = "@FirewallAPI.dll,-28752";

/// The firewall on one kind of network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guard {
    /// [`DOMAIN`], [`PRIVATE`] or [`PUBLIC`].
    pub network: i32,
    /// This PC is on such a network now.
    pub current: bool,
    pub on: bool,
    /// Nothing comes in, whatever the rules say.
    pub closed: bool,
    /// Says when it keeps an app out.
    pub tells: bool,
    /// What no rule is about may come in.
    pub open: bool,
}

/// What can be turned on and off for each kind of network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Firewall,
    Closed,
    Tells,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Rule {
    pub name: String,
    pub about: String,
    /// As Windows calls it; empty for rules of no group.
    pub group: String,
    /// The program it is about; empty: any.
    pub program: String,
    pub service: String,
    /// The Store app it is about, by its SID.
    pub package: String,
    pub protocol: i32,
    pub local_ports: String,
    pub remote_ports: String,
    pub remote_addresses: String,
    pub incoming: bool,
    pub enabled: bool,
    pub networks: i32,
    pub allow: bool,
}

impl Rule {
    /// What tells it from others.
    pub fn key(&self) -> u64 {
        let protocol = self.protocol.to_string();
        let parts = [
            self.name.as_str(),
            &self.group,
            &self.program,
            &self.service,
            &self.package,
            &protocol,
            &self.local_ports,
            &self.remote_ports,
            &self.remote_addresses,
            if self.incoming { "in" } else { "out" },
            if self.allow { "yes" } else { "no" },
        ];
        // FNV-1a: the same in every process.
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for b in parts.join("\0").bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// The app it belongs to ([`App::key`]).
    pub fn app(&self) -> String {
        match self.group.as_str() {
            "" => format!("{}\0{}", self.name, self.program.to_lowercase()),
            g => g.to_string(),
        }
    }

    pub fn on(&self, network: i32) -> bool {
        self.networks & network != 0
    }

    /// "TCP", "UDP", "Any", "ICMP" ...
    pub fn protocol_name(&self) -> String {
        match self.protocol {
            p if p == NET_FW_IP_PROTOCOL_ANY.0 => "Any".into(),
            p if p == NET_FW_IP_PROTOCOL_TCP.0 => "TCP".into(),
            p if p == NET_FW_IP_PROTOCOL_UDP.0 => "UDP".into(),
            1 => "ICMP".into(),
            2 => "IGMP".into(),
            41 => "IPv6".into(),
            47 => "GRE".into(),
            58 => "ICMPv6".into(),
            n => format!("No. {n}"),
        }
    }

    /// On networks of this kind it holds no more; a rule of no networks is off.
    fn remove(&mut self, network: i32) {
        match self.networks & EVERY & !network {
            0 => self.enabled = false,
            left => self.networks = left,
        }
    }

    fn add(&mut self, network: i32) {
        if !self.enabled {
            self.enabled = true;
            self.networks = network;
        } else if !self.on(network) {
            self.networks |= network;
        }
    }
}

/// An app, or a part of Windows, with rules about what comes in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub key: String,
    pub name: String,
    pub program: String,
    /// It may be reached on such networks.
    pub private: bool,
    pub public: bool,
    /// Its rules come as a group.
    pub group: bool,
}

fn reached(rules: &[&Rule], network: i32) -> bool {
    let has = |allow: bool| {
        rules
            .iter()
            .any(|r| r.enabled && r.allow == allow && r.on(network))
    };
    has(true) && !has(false)
}

/// The apps some rule lets in or keeps out, by name, as Windows 7 listed them. `name` says
/// what a group is called.
pub fn apps(rules: &[Rule], name: impl Fn(&str) -> String) -> Vec<App> {
    let mut by: HashMap<String, Vec<&Rule>> = HashMap::new();
    for r in rules.iter().filter(|r| r.incoming) {
        by.entry(r.app()).or_default().push(r);
    }
    let mut v: Vec<App> = by
        .into_iter()
        .filter_map(|(key, r)| {
            let group = !r[0].group.is_empty();
            // A group of Windows' that only keeps things out is no app.
            if group && !r.iter().any(|r| r.allow) {
                return None;
            }
            Some(App {
                name: if group { name(&key) } else { r[0].name.clone() },
                program: r
                    .iter()
                    .map(|r| r.program.clone())
                    .find(|p| !p.is_empty())
                    .unwrap_or_default(),
                private: reached(&r, PRIVATE),
                public: reached(&r, PUBLIC),
                group,
                key,
            })
        })
        .collect();
    v.sort_by_cached_key(|a| (a.name.to_lowercase(), a.program.to_lowercase()));
    v
}

/// What the rules of one app have to become for it to be reached on such networks, or not.
fn let_in(rules: &mut [Rule], network: i32, yes: bool) {
    if !yes {
        for r in rules.iter_mut().filter(|r| r.allow && r.enabled) {
            r.remove(network);
        }
        return;
    }
    let some = rules.iter().any(|r| r.allow);
    for r in rules {
        match r.allow {
            true => r.add(network),
            // All its rules keep it out: they let it in now.
            false if !some => {
                (r.allow, r.enabled, r.networks) = (true, true, network);
            }
            false if r.enabled => r.remove(network),
            false => {}
        }
    }
}

/// A rule to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct New {
    pub name: String,
    /// Empty: any.
    pub program: String,
    /// TCP (or UDP) ports, such as "80,443,5000-5010"; empty: any, and any protocol.
    pub ports: String,
    pub udp: bool,
    pub incoming: bool,
    pub allow: bool,
    pub networks: i32,
}

/// Reads ports such as "80, 443, 5000-5010" as rules want them. `Err` says what is wrong.
pub fn parse_ports(s: &str) -> Result<String, String> {
    let mut out = Vec::new();
    for p in s.split([',', ' ', ';']).filter(|p| !p.is_empty()) {
        let one = |t: &str| t.parse::<u16>().ok().filter(|n| *n > 0);
        let good = match p.split_once('-') {
            Some((a, b)) => matches!((one(a), one(b)), (Some(a), Some(b)) if a < b),
            None => one(p).is_some(),
        };
        if !good {
            return Err(format!("{p} is not a port: they go from 1 to 65535"));
        }
        out.push(p);
    }
    match out.is_empty() {
        true => Err("Type the ports, such as 80 or 5000-5010".into()),
        false => Ok(out.join(",")),
    }
}

// --- Asking Windows ---------------------------------------------------------------------------

fn policy() -> crate::Result<INetFwPolicy2> {
    // SAFETY: COM is initialized on this thread; a documented class.
    unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
}

fn text(b: crate::Result<BSTR>) -> String {
    b.map(|b| String::from_utf16_lossy(&b)).unwrap_or_default()
}

/// What Windows calls a thing that it names by a place in a file ("@FirewallAPI.dll,-28502").
pub fn resolve(s: &str) -> String {
    if !s.starts_with('@') {
        return s.into();
    }
    let w = crate::wide(s);
    let mut out = [0u16; 512];
    // SAFETY: a NUL-terminated text; the binding passes the buffer's length.
    match unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut out, None) } {
        Ok(()) => {
            let n = out.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16_lossy(&out[..n])
        }
        Err(_) => s.into(),
    }
}

/// The firewall on every kind of network.
pub fn guards() -> crate::Result<Vec<Guard>> {
    let p = policy()?;
    // SAFETY: a live interface on its own thread.
    unsafe {
        let now = p.CurrentProfileTypes().unwrap_or(0);
        [PRIVATE, PUBLIC, DOMAIN]
            .into_iter()
            .map(|network| {
                let t = NET_FW_PROFILE_TYPE2(network);
                Ok(Guard {
                    network,
                    current: now & network != 0,
                    on: p.get_FirewallEnabled(t)?.as_bool(),
                    closed: p.get_BlockAllInboundTraffic(t)?.as_bool(),
                    tells: !p.get_NotificationsDisabled(t)?.as_bool(),
                    open: p.get_DefaultInboundAction(t)? == NET_FW_ACTION_ALLOW,
                })
            })
            .collect()
    }
}

/// Whether what is set here holds: an organization's rules may come before.
pub fn ours() -> bool {
    // SAFETY: a live interface on its own thread.
    policy().is_ok_and(|p| unsafe {
        p.LocalPolicyModifyState()
            .map_or(true, |s| s == NET_FW_MODIFY_STATE_OK)
    })
}

/// Firewalls of other makers that told Windows about themselves.
pub fn others() -> Vec<String> {
    // SAFETY: COM is initialized on this thread; live interfaces.
    unsafe {
        let Ok(all) =
            CoCreateInstance::<_, INetFwProducts>(&NetFwProducts, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let n = all.Count().unwrap_or(0);
        (0..n)
            .filter_map(|i| Some(text(all.Item(i).ok()?.DisplayName())))
            .filter(|n| !n.is_empty())
            .collect()
    }
}

fn read(r: &INetFwRule) -> crate::Result<Rule> {
    // SAFETY: a live interface on its own thread.
    unsafe {
        Ok(Rule {
            name: resolve(&text(r.Name())),
            about: resolve(&text(r.Description())),
            group: text(r.Grouping()),
            program: text(r.ApplicationName()),
            service: text(r.ServiceName()),
            package: r
                .cast::<INetFwRule3>()
                .map(|r| text(r.LocalAppPackageId()))
                .unwrap_or_default(),
            protocol: r.Protocol()?,
            local_ports: text(r.LocalPorts()),
            remote_ports: text(r.RemotePorts()),
            remote_addresses: text(r.RemoteAddresses()),
            incoming: r.Direction()? == NET_FW_RULE_DIR_IN,
            enabled: r.Enabled()?.as_bool(),
            networks: r.Profiles()?,
            allow: r.Action()? == NET_FW_ACTION_ALLOW,
        })
    }
}

/// Calls `f` with every rule.
fn each(
    all: &INetFwRules,
    mut f: impl FnMut(&INetFwRule, Rule) -> crate::Result<()>,
) -> crate::Result<()> {
    // SAFETY: live interfaces on their own thread; the array is as long as the binding says,
    // and each VARIANT is cleared when it is dropped.
    unsafe {
        let list: IEnumVARIANT = all._NewEnum()?.cast()?;
        loop {
            let mut one = [VARIANT::default()];
            let mut n = 0;
            if list.Next(&mut one, &mut n).is_err() || n == 0 {
                return Ok(());
            }
            let Ok(d) = IDispatch::try_from(&one[0]) else {
                continue;
            };
            let r: INetFwRule = d.cast()?;
            if let Ok(rule) = read(&r) {
                f(&r, rule)?;
            }
        }
    }
}

/// Every rule.
pub fn rules() -> crate::Result<Vec<Rule>> {
    let mut out = Vec::new();
    // SAFETY: a live interface on its own thread.
    let all = unsafe { policy()?.Rules()? };
    each(&all, |_, r| {
        out.push(r);
        Ok(())
    })?;
    Ok(out)
}

/// Whether some of a group's rules hold on such networks.
pub fn group_on(group: &str, network: i32) -> crate::Result<bool> {
    let rules = rules()?;
    Ok(rules
        .iter()
        .any(|r| r.group == group && r.enabled && r.allow && r.on(network)))
}

// --- Changing it (administrators only) --------------------------------------------------------

pub fn set(network: i32, part: Part, on: bool) -> crate::Result<()> {
    let p = policy()?;
    let t = NET_FW_PROFILE_TYPE2(network);
    // SAFETY: a live interface on its own thread.
    unsafe {
        match part {
            Part::Firewall => p.put_FirewallEnabled(t, on.into()),
            Part::Closed => p.put_BlockAllInboundTraffic(t, on.into()),
            Part::Tells => p.put_NotificationsDisabled(t, (!on).into()),
        }
    }
}

/// Turns a group of rules on or off on networks of these kinds.
pub fn set_group(group: &str, networks: i32, on: bool) -> crate::Result<()> {
    // SAFETY: a live interface on its own thread, a string that outlives the call.
    unsafe { policy()?.EnableRuleGroup(networks, &BSTR::from(group), on.into()) }
}

/// Turns the rule (or rules) with this key on or off.
pub fn set_rule(key: u64, on: bool) -> crate::Result<()> {
    // SAFETY: live interfaces on their own thread.
    unsafe {
        each(&policy()?.Rules()?, |r, rule| {
            if rule.key() == key && rule.enabled != on {
                r.SetEnabled(on.into())?;
            }
            Ok(())
        })
    }
}

/// Deletes the rule with this key.
pub fn delete_rule(key: u64) -> crate::Result<()> {
    // SAFETY: live interfaces on their own thread; strings outlive the calls.
    unsafe {
        let all = policy()?.Rules()?;
        let mut found = Vec::new();
        each(&all, |r, rule| {
            if rule.key() == key {
                found.push(r.clone());
            }
            Ok(())
        })?;
        for (i, r) in found.iter().enumerate() {
            // Rules are removed by their names, which others may have too.
            let name = BSTR::from(format!("CrowShell deletes this {}-{i}", std::process::id()));
            r.SetName(&name)?;
            all.Remove(&name)?;
        }
    }
    Ok(())
}

/// Lets the app with this key ([`App::key`]) be reached on networks of a kind, or not.
pub fn set_app(key: &str, network: i32, yes: bool) -> crate::Result<()> {
    if key.starts_with('@') {
        return set_group(key, network, yes);
    }
    // SAFETY: live interfaces on their own thread.
    unsafe {
        let mut found: Vec<(INetFwRule, Rule)> = Vec::new();
        each(&policy()?.Rules()?, |r, rule| {
            if rule.incoming && rule.app() == key {
                found.push((r.clone(), rule));
            }
            Ok(())
        })?;
        let before: Vec<Rule> = found.iter().map(|f| f.1.clone()).collect();
        let mut after = before.clone();
        let_in(&mut after, network, yes);
        for ((r, _), (was, is)) in found.iter().zip(before.iter().zip(&after)) {
            if was.allow != is.allow {
                r.SetAction(action(is.allow))?;
            }
            if was.networks != is.networks {
                r.SetProfiles(is.networks)?;
            }
            if was.enabled != is.enabled {
                r.SetEnabled(is.enabled.into())?;
            }
        }
    }
    Ok(())
}

fn action(allow: bool) -> windows::Win32::NetworkManagement::WindowsFirewall::NET_FW_ACTION {
    match allow {
        true => NET_FW_ACTION_ALLOW,
        false => NET_FW_ACTION_BLOCK,
    }
}

/// Makes a rule.
pub fn add(n: &New) -> crate::Result<()> {
    // SAFETY: live interfaces on their own thread; strings outlive the calls.
    unsafe {
        let all = policy()?.Rules()?;
        let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        r.SetName(&BSTR::from(&n.name))?;
        r.SetDescription(&BSTR::from("Made with CrowShell"))?;
        if !n.program.is_empty() {
            r.SetApplicationName(&BSTR::from(&n.program))?;
        }
        if !n.ports.is_empty() {
            let protocol = match n.udp {
                true => NET_FW_IP_PROTOCOL_UDP,
                false => NET_FW_IP_PROTOCOL_TCP,
            };
            // The ports mean nothing before the protocol is known.
            r.SetProtocol(protocol.0)?;
            let ports = BSTR::from(&n.ports);
            match n.incoming {
                true => r.SetLocalPorts(&ports)?,
                false => r.SetRemotePorts(&ports)?,
            }
        }
        r.SetDirection(match n.incoming {
            true => NET_FW_RULE_DIR_IN,
            false => NET_FW_RULE_DIR_OUT,
        })?;
        r.SetAction(action(n.allow))?;
        r.SetProfiles(n.networks & EVERY)?;
        r.SetEnabled(true.into())?;
        all.Add(&r)
    }
}

/// The firewall as Windows came with it: rules that programs and people made are gone.
pub fn reset() -> crate::Result<()> {
    // SAFETY: a live interface on its own thread.
    unsafe { policy()?.RestoreLocalFirewallDefaults() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, allow: bool, enabled: bool, networks: i32) -> Rule {
        Rule {
            name: name.into(),
            program: r"C:\Game\game.exe".into(),
            incoming: true,
            enabled,
            allow,
            networks,
            ..Default::default()
        }
    }

    fn state(r: &[Rule]) -> (bool, bool) {
        let v = apps(r, str::to_string);
        assert_eq!(v.len(), 1);
        (v[0].private, v[0].public)
    }

    #[test]
    fn an_app_is_let_in_and_kept_out() {
        // As Windows' question leaves it: two rules, TCP's and UDP's.
        let mut r = vec![rule("Game", true, true, PRIVATE); 2];
        r[1].protocol = 17;
        assert_eq!(state(&r), (true, false));
        let_in(&mut r, PUBLIC, true);
        assert_eq!(state(&r), (true, true));
        assert_eq!(r[0].networks, PRIVATE | PUBLIC);
        let_in(&mut r, PRIVATE, false);
        assert_eq!(state(&r), (false, true));
        let_in(&mut r, PUBLIC, false);
        assert_eq!(state(&r), (false, false));
        assert!(!r[0].enabled);
        let_in(&mut r, PRIVATE, true);
        assert_eq!((state(&r), r[0].networks), ((true, false), PRIVATE));
        // Everywhere is every bit there is.
        let mut r = vec![rule("Game", true, true, i32::MAX)];
        let_in(&mut r, PUBLIC, false);
        assert_eq!(
            (state(&r), r[0].networks),
            ((true, false), DOMAIN | PRIVATE)
        );
    }

    #[test]
    fn what_was_refused_can_be_allowed() {
        let mut r = vec![rule("Game", false, true, PUBLIC)];
        assert_eq!(state(&r), (false, false));
        let_in(&mut r, PRIVATE, true);
        assert_eq!(state(&r), (true, false));
        let mut r = vec![
            rule("Game", true, true, PRIVATE),
            rule("Game", false, true, PUBLIC | PRIVATE),
        ];
        assert_eq!(state(&r), (false, false));
        let_in(&mut r, PRIVATE, true);
        assert_eq!((state(&r), r[1].networks), ((true, false), PUBLIC));
    }

    #[test]
    fn keys_tell_rules_apart_and_survive_changes() {
        let a = rule("Game", true, true, PRIVATE);
        let mut b = a.clone();
        (b.enabled, b.networks) = (false, PUBLIC);
        assert_eq!(a.key(), b.key());
        b.protocol = 17;
        assert_ne!(a.key(), b.key());
        assert_ne!(a.key(), rule("Game", false, true, PRIVATE).key());
    }

    #[test]
    fn ports_are_checked() {
        assert_eq!(
            parse_ports("80, 443 5000-5010").unwrap(),
            "80,443,5000-5010"
        );
        for bad in ["", "0", "70000", "a", "90-80", "1-", "-1"] {
            assert!(parse_ports(bad).is_err(), "{bad}");
        }
    }

    /// Reads only.
    #[test]
    fn reads_the_firewall() {
        let _com = crate::com::init_mta().unwrap();
        assert_eq!(guards().unwrap().len(), 3);
        let t = std::time::Instant::now();
        let r = rules().unwrap();
        let took = t.elapsed();
        let a = apps(&r, resolve);
        eprintln!(
            "{} rules in {took:?}, {} apps, {:?}",
            r.len(),
            a.len(),
            others()
        );
        assert!(!r.is_empty());
        let mut keys: Vec<u64> = r.iter().map(Rule::key).collect();
        keys.sort_unstable();
        keys.dedup();
        eprintln!("{} distinct keys", keys.len());
    }
}
