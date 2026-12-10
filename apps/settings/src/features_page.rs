//! Settings > Windows features: parts of Windows that can be turned on and off ("features"),
//! and those that can be added and removed ("capabilities": languages, tools, RSAT).
//!
//! Anyone may read the features (WMI, `Win32_OptionalFeature`); the capabilities and every
//! change need an administrator and go through DISM in this program run elevated
//! (`crate::elevate`).

use crow_win32::dism::{Session, State};
use crow_win32::elevated::{Teller, unword, word};
use crow_win32::hw::wmi::Wmi;
use crow_win32::{Win, region, session};

use crate::elevate;
use crate::page::{Armed, Form, Group, Note, Row, Source, Tone, Typed, Worker, button};

const FIND: usize = 1;
const SHOW: usize = 2;
const RESTART: usize = 3;
const ALL: usize = 4;
const CLEAR: usize = 5;
/// Feature `i`'s switch and the button of what is in it; capability `i`'s button.
const SWITCH: usize = 1000;
const PARTS: usize = 2000;
const EXTRA: usize = 10_000;

/// A part of Windows in plain words: its name, what it is called here, what it is for.
struct Known(&'static str, &'static str, &'static str);

struct Topic {
    title: &'static str,
    glyph: char,
    features: &'static [Known],
}

#[rustfmt::skip]
const TOPICS: [Topic; 4] = [
    Topic { title: "Virtual PCs", glyph: '\u{E7F4}', features: &[
        Known("Microsoft-Windows-Subsystem-Linux", "Windows Subsystem for Linux (old)", "Linux programs. What the Store and \"wsl --install\" bring doesn't need this."),
        Known("VirtualMachinePlatform", "Virtual Machine Platform", "What Linux (WSL 2) and Android run on"),
        Known("Containers-DisposableClientVM", "Windows Sandbox", "A throwaway Windows, to try programs you don't trust"),
        Known("Microsoft-Hyper-V-All", "Hyper-V", "PCs inside this PC. Some other virtual PC programs and game cheat guards mind it."),
        Known("HypervisorPlatform", "Windows Hypervisor Platform", "Lets VirtualBox, VMware and Android emulators run beside Hyper-V"),
        Known("Containers", "Containers", "Windows containers, for Docker"),
    ] },
    Topic { title: "For older programs", glyph: '\u{E81C}', features: &[
        Known("NetFx3", ".NET Framework 3.5", "Programs from before 2012 ask for it (with 2.0 and 3.0)"),
        Known("NetFx4-AdvSrvs", ".NET Framework 4.8 services", "Newer programs use the rest of it, which is always there"),
        Known("LegacyComponents", "Legacy components", "Old parts of Windows that old games ask for"),
        Known("DirectPlay", "DirectPlay", "Games on the network from around 2000"),
        Known("SMB1Protocol", "SMB 1 file sharing", "For network drives from before 2007. Not safe: worms spread through it."),
        Known("Windows-Identity-Foundation", "Windows Identity Foundation", "Very old company programs sign in with it"),
    ] },
    Topic { title: "Media, documents and printing", glyph: '\u{E8A5}', features: &[
        Known("MediaPlayback", "Media features", "What programs play music and films with. CrowShell's Player needs it."),
        Known("WindowsMediaPlayer", "Windows Media Player (old)", "CrowShell's Player has taken its place"),
        Known("Printing-PrintToPDFServices-Features", "Print to PDF", "A printer that makes PDF files"),
        Known("Printing-XPSServices-Features", "Print to XPS", "A printer that makes XPS files, which few can open"),
        Known("Printing-Foundation-Features", "Print services", "Printers on the internet and on old networks"),
        Known("SearchEngine-Client-Package", "Windows Search", "The index that finds words inside files"),
        Known("WorkFolders-Client", "Work Folders", "Files kept in step with a company's server"),
        Known("TIFFIFilter", "Search in scanned pages", "Finds words in TIFF pictures"),
    ] },
    Topic { title: "Network", glyph: '\u{E839}', features: &[
        Known("TelnetClient", "Telnet", "A very old way to reach other computers; nothing it sends is secret"),
        Known("TFTP", "TFTP", "Sends files to routers and other small devices"),
        Known("ServicesForNFS-ClientOnly", "NFS", "Files on Linux and Unix servers"),
        Known("SmbDirect", "SMB Direct", "Faster shared folders, with special network cards"),
        Known("MSRDC-Infrastructure", "Remote differential compression", "Sends only what changed in a file"),
        Known("SimpleTCP", "Simple TCP/IP services", "Echo, daytime and the like. Nobody needs them."),
        Known("DataCenterBridging", "Data center bridging", "For the networks of data centers"),
    ] },
];

/// Features people don't come across: shown when they are asked for.
#[rustfmt::skip]
const RARE: [Known; 9] = [
    Known("IIS-WebServerRole", "Web server (IIS)", "Web pages and FTP from this PC"),
    Known("MSMQ-Container", "Message queues (MSMQ)", "Company programs send each other messages with it"),
    Known("DirectoryServices-ADAM-Client", "Directory services (AD LDS)", "A company's directory, for developers"),
    Known("HostGuardian", "Guarded host", "For servers that run shielded virtual PCs"),
    Known("Client-DeviceLockdown", "Device lockdown", "For kiosks: what a PC may do is cut down"),
    Known("Client-ProjFS", "Projected file system", "Lets developers' tools show files that aren't there yet"),
    Known("WAS-WindowsActivationService", "Process activation service", "Starts programs for the web server"),
    Known("AppServerClient", "Remote app server", "Programs on this PC used from others"),
    Known("Sysmon", "Sysmon", "Writes down what programs do, for security people"),
];

/// Capabilities in plain words, by the start of their names.
#[rustfmt::skip]
const EXTRAS: [Known; 30] = [
    Known("OpenSSH.Client", "OpenSSH client", "The ssh command, to reach other computers"),
    Known("OpenSSH.Server", "OpenSSH server", "Others reach this PC with ssh"),
    Known("NetFX3", ".NET Framework 3.5", "Programs from before 2012 ask for it"),
    Known("Microsoft.Windows.Notepad.System", "Notepad (old)", "CrowShell's Notepad has taken its place"),
    Known("Microsoft.Windows.PowerShell.ISE", "PowerShell ISE", "An editor for scripts"),
    Known("Media.WindowsMediaPlayer", "Windows Media Player (old)", "CrowShell's Player has taken its place"),
    Known("App.StepsRecorder", "Steps Recorder", "Pictures of what you click, to show somebody"),
    Known("App.WirelessDisplay.Connect", "Wireless display", "Other devices show their screen on this PC"),
    Known("Browser.InternetExplorer", "Internet Explorer mode", "Old company pages in Edge"),
    Known("Hello.Face", "Face recognition", "Signing in with Windows Hello's camera"),
    Known("Accessibility.Braille", "Braille", "Braille displays for Narrator"),
    Known("MathRecognizer", "Math recognizer", "Sums written by hand"),
    Known("Print.Fax.Scan", "Fax and Scan", "Windows' own program for both"),
    Known("Print.Management.Console", "Print management", "For those who look after many printers"),
    Known("XPS.Viewer", "XPS viewer", "Opens XPS documents"),
    Known("Microsoft.Windows.Console.Legacy", "Old console", "The Command Prompt window of Windows 7"),
    Known("VBSCRIPT", "VBScript", "Old scripts. Malware likes them too; Microsoft takes them out of Windows."),
    Known("WMIC", "WMIC", "An old command that asks Windows about the PC"),
    Known("Network.Irda", "Infrared", "IrDA devices"),
    Known("SNMP.Client", "SNMP", "Lets network tools watch this PC"),
    Known("WMI-SNMP-Provider", "SNMP for WMI", "Asks other devices by SNMP"),
    Known("RIP.Listener", "RIP listener", "Learns routes from old routers"),
    Known("RasCMAK", "VPN package maker", "Connection Manager Administration Kit"),
    Known("Tools.Graphics.DirectX", "Graphics tools", "For those who write games"),
    Known("Tools.DeveloperMode.Core", "Developer mode tools", "For those who write apps"),
    Known("Tpm.TpmDiagnostics", "TPM diagnostics", "Asks the security chip how it is"),
    Known("Msix.PackagingTool.Driver", "MSIX packaging", "Makes app packages"),
    Known("Microsoft.Wallpapers.Extended", "More wallpapers", "Windows' themes"),
    Known("OneCoreUAP.OneSync", "Mail and calendar sync", "Exchange accounts in Windows' apps"),
    Known("Microsoft.WebDriver", "Edge WebDriver", "Tests for web pages"),
];

/// The feature that `name` is a part of, in the tree Windows shows.
fn parent(name: &str) -> Option<&'static str> {
    Some(match name {
        "Microsoft-Hyper-V" | "Microsoft-Hyper-V-Tools-All" => "Microsoft-Hyper-V-All",
        "Microsoft-Hyper-V-Hypervisor"
        | "Microsoft-Hyper-V-Services"
        | "Microsoft-Hyper-V-Management-Clients"
        | "Microsoft-Hyper-V-Management-PowerShell" => "Microsoft-Hyper-V-All",
        "Containers-HNS" | "Containers-SDN" | "Containers-Server-For-Application-Guard" => {
            "Containers"
        }
        "SMB1Protocol-Client" | "SMB1Protocol-Server" | "SMB1Protocol-Deprecation" => {
            "SMB1Protocol"
        }
        "NetFx4Extended-ASPNET45" | "WCF-Services45" => "NetFx4-AdvSrvs",
        "ClientForNFS-Infrastructure" | "NFS-Administration" => "ServicesForNFS-ClientOnly",
        "IIS-WebServerRole"
        | "MSMQ-Container"
        | "Client-DeviceLockdown"
        | "Client-ProjFS"
        | "WAS-WindowsActivationService"
        | "Printing-Foundation-Features" => return None,
        n if n.starts_with("IIS-") => "IIS-WebServerRole",
        n if n.starts_with("MSMQ-") => "MSMQ-Container",
        n if n.starts_with("WCF-HTTP-Activation45") => "NetFx4-AdvSrvs",
        n if n.starts_with("WCF-") && n.ends_with("45") => "NetFx4-AdvSrvs",
        "WCF-HTTP-Activation" | "WCF-NonHTTP-Activation" => "NetFx3",
        n if n.starts_with("WAS-") => "WAS-WindowsActivationService",
        n if n.starts_with("Printing-Foundation-") => "Printing-Foundation-Features",
        n if n.starts_with("Client-") => "Client-DeviceLockdown",
        "Sysmon-Service" => "Sysmon",
        _ => return None,
    })
}

struct Feature {
    name: String,
    /// In the user's language; may be empty.
    caption: String,
    on: bool,
}

struct Extra {
    name: String,
    on: bool,
}

enum Msg {
    Features(Result<Vec<Feature>, String>),
    Extras(Result<Vec<Extra>, Note>),
    /// Percent.
    Step(u32),
    Changed {
        feature: bool,
        name: String,
        on: bool,
        /// Whether Windows has to restart.
        end: Result<bool, Note>,
    },
}

pub struct FeaturesPage {
    features: Option<Result<Vec<Feature>, String>>,
    extras: Option<Vec<Extra>>,
    /// What is being turned on or off, and how far it is.
    doing: Option<(String, u32)>,
    restart: bool,
    /// The feature whose parts show.
    open: Option<String>,
    all: bool,
    find: Form<1>,
    armed: Armed,
    worker: Worker<Msg>,
}

fn read_features() -> Result<Vec<Feature>, String> {
    let rows = Wmi::connect(r"root\cimv2")
        .and_then(|w| {
            w.query(
                "SELECT Name, Caption, InstallState FROM Win32_OptionalFeature",
                &["Name", "Caption", "InstallState"],
            )
        })
        .map_err(|e| e.message())?;
    let one = |r: Vec<crow_win32::hw::wmi::Value>| {
        // 3: the files for it are gone.
        let state = r[2].number().unwrap_or(0.0) as u32;
        (state != 3).then(|| Feature {
            name: r[0].text().unwrap_or_default().to_string(),
            caption: r[1].text().unwrap_or_default().to_string(),
            on: state == 1,
        })
    };
    let mut v: Vec<Feature> = rows.into_iter().filter_map(one).collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(v)
}

/// What an extra is called and for: "Language.Speech~~~de-DE~0.0.1.0" is "German (Germany)",
/// "Speech recognition".
fn extra_words(name: &str) -> (String, String) {
    let mut parts = name.split('~');
    let base = parts.next().unwrap_or_default();
    let language = parts.nth(2).unwrap_or_default();
    if let Some(kind) = base.strip_prefix("Language.") {
        let what = match kind {
            "Basic" => "Typing and spelling",
            "Handwriting" => "Handwriting",
            "OCR" => "Reading text in pictures",
            "Speech" => "Speech recognition",
            "TextToSpeech" => "Voices that read aloud",
            "LocaleData" => "Formats",
            k if k.starts_with("Fonts") => "Fonts",
            k => k,
        };
        let language = match language {
            // Fonts are named after the script: "Language.Fonts.Jpan".
            "" | "und" => kind.rsplit('.').next().unwrap_or_default(),
            l => l,
        };
        if language.contains('-') {
            return (region::language_name(language), what.into());
        }
        return (
            format!("{what}: {language}"),
            "Letters of other scripts".into(),
        );
    }
    if let Some(tool) = base.strip_prefix("Rsat.") {
        let tool = tool.trim_end_matches(".Tools").replace('.', " ");
        return (
            format!("RSAT: {tool}"),
            "For those who look after Windows servers".into(),
        );
    }
    if let Some(k) = EXTRAS.iter().find(|k| base.starts_with(k.0)) {
        return (k.1.into(), k.2.into());
    }
    if base.starts_with("Microsoft.Windows.Wifi.") || base.starts_with("Microsoft.Windows.Ethernet")
    {
        let model = base.rsplit('.').next().unwrap_or_default();
        let maker = base.rsplit('.').nth(1).unwrap_or_default();
        return (
            format!("Driver: {maker} {model}"),
            "For a network card".into(),
        );
    }
    (base.replace('.', " "), String::new())
}

/// Whether an extra is worth showing without being looked for.
fn usual_extra(e: &Extra) -> bool {
    let known = EXTRAS.iter().any(|k| e.name.starts_with(k.0));
    known || (e.on && e.name.starts_with("Language."))
}

/// Parts of Windows' own innards, which are never shown.
fn hidden_extra(name: &str) -> bool {
    [
        "ServerCore",
        "Windows.",
        "Microsoft.Onecore",
        "Microsoft.Windows.Sense",
        "DirectX.",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

fn known(name: &str) -> Option<&'static Known> {
    let mut topics = TOPICS.iter().flat_map(|t| t.features).chain(&RARE);
    topics.find(|k| k.0 == name)
}

impl Feature {
    fn title(&self) -> String {
        match known(&self.name) {
            Some(k) => k.1.into(),
            None if self.caption.is_empty() => self.name.replace('-', " "),
            None => self.caption.clone(),
        }
    }

    fn about(&self) -> String {
        match known(&self.name) {
            Some(k) => k.2.into(),
            None => self.name.clone(),
        }
    }

    /// Turning it on takes a second click.
    fn unsafe_on(&self) -> bool {
        self.name.starts_with("SMB1Protocol") || self.name == "TelnetClient"
    }
}

impl FeaturesPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            features: None,
            extras: None,
            doing: None,
            restart: false,
            open: None,
            all: false,
            find: Form::default(),
            armed: Armed::default(),
            worker: Worker::new(win),
        };
        p.worker.run(|r| r.send(Msg::Features(read_features())));
        p.take();
        p
    }

    fn list(&self) -> &[Feature] {
        match &self.features {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        for m in self.worker.take() {
            match m {
                Msg::Features(f) => self.features = Some(f),
                Msg::Extras(Ok(mut v)) => {
                    v.retain(|e| !hidden_extra(&e.name));
                    v.sort_by_cached_key(|e| extra_words(&e.name).0.to_lowercase());
                    self.extras = Some(v);
                    self.doing = None;
                }
                Msg::Extras(Err(n)) => {
                    self.doing = None;
                    note = n;
                }
                Msg::Step(n) => {
                    if let Some(d) = &mut self.doing {
                        d.1 = n;
                    }
                }
                Msg::Changed {
                    feature,
                    name,
                    on,
                    end,
                } => {
                    self.doing = None;
                    match end {
                        Ok(restart) => {
                            self.restart |= restart;
                            note = Some(("Done".into(), false));
                            if !feature {
                                let mut all = self.extras.iter_mut().flatten();
                                if let Some(e) = all.find(|e| e.name == name) {
                                    e.on = on;
                                }
                            }
                        }
                        Err(n) => note = n,
                    }
                }
            }
        }
        note
    }

    fn change(&mut self, feature: bool, name: String, title: String, on: bool) -> Note {
        if let Some((doing, _)) = &self.doing {
            return Some((format!("Wait until this is done: {doing}"), true));
        }
        let verb = match (feature, on) {
            (true, true) => "Turning on",
            (true, false) => "Turning off",
            (false, true) => "Adding",
            (false, false) => "Removing",
        };
        self.doing = Some((format!("{verb} {title}"), 0));
        self.worker.then(move |r| {
            let what = if feature { "feature" } else { "capability" };
            let to = if on { "on" } else { "off" };
            let mut restart = false;
            let mut last = 0;
            let end = elevate::ask(&format!("{what} {} {to}", word(&name)), |l| {
                if l == "restart" {
                    restart = true;
                } else if let Ok(n) = l.parse::<u32>()
                    && n != last
                {
                    last = n;
                    r.send(Msg::Step(n));
                }
            });
            r.send(Msg::Changed {
                feature,
                name,
                on,
                end: end.map(|()| restart),
            });
            if feature {
                r.send(Msg::Features(read_features()));
            }
        });
        None
    }

    fn feature_row(&self, i: usize, glyph: char, all: bool) -> Vec<Row> {
        let f = &self.list()[i];
        let parts: Vec<usize> = (0..self.list().len())
            .filter(|j| parent(&self.list()[*j].name) == Some(f.name.as_str()))
            .collect();
        let warn = f.unsafe_on() && f.on;
        let mut row = Row::new(glyph, f.title(), f.about())
            .switched(f.on, SWITCH + i)
            .tone(if warn { Tone::Warning } else { Tone::Plain });
        let open = self.open.as_ref() == Some(&f.name);
        if !parts.is_empty() {
            let on = parts.iter().filter(|p| self.list()[**p].on).count();
            let label = match open {
                true => "Close".to_string(),
                false if on == 0 => format!("{} parts", parts.len()),
                false => format!("{on} of {} parts", parts.len()),
            };
            row = row.with(vec![button(label, PARTS + i)]);
        }
        let mut rows = vec![row];
        if open && !all {
            for j in parts {
                rows.push(
                    Row::new('\u{E76C}', self.list()[j].title(), self.list()[j].about())
                        .switched(self.list()[j].on, SWITCH + j),
                );
            }
        }
        rows
    }

    fn at(&self, name: &str) -> Option<usize> {
        self.list().iter().position(|f| f.name == name)
    }

    fn top(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some((doing, n)) = &self.doing {
            let sub = match n {
                0 => "Windows is getting ready; this can take minutes".to_string(),
                n => format!("{n} %"),
            };
            rows.push(Row::new('\u{E895}', doing, sub).tone(Tone::Warning));
        }
        if self.restart {
            rows.push(
                Row::new(
                    '\u{E777}',
                    "Restart to finish",
                    "What was changed takes effect when Windows restarts",
                )
                .tone(Tone::Warning)
                .with(vec![self.armed.button("Restart now", RESTART)]),
            );
        }
        let mut find = Row::new(
            '\u{E721}',
            "Find a feature",
            "Also among the rare ones, languages and tools",
        )
        .field(self.find.field(0, "Type its name", FIND, 220.0));
        if !self.find.get(0).is_empty() {
            find = find.with(vec![button("Clear", CLEAR)]);
        }
        rows.push(find);
        rows
    }

    fn extra_row(&self, i: usize, e: &Extra) -> Row {
        let (title, about) = extra_words(&e.name);
        let glyph = match e.name.starts_with("Language.") {
            true => '\u{E775}',
            false => '\u{E74C}',
        };
        let state = if e.on { "Installed" } else { "Not installed" };
        let sub = match about.is_empty() {
            true => state.to_string(),
            false => format!("{state} \u{B7} {about}"),
        };
        let b = match e.on {
            true => self.armed.button("Remove", EXTRA + i),
            false => button("Add", EXTRA + i),
        };
        Row::new(glyph, title, sub)
            .tone(if e.on { Tone::Good } else { Tone::Plain })
            .with(vec![b])
    }

    fn found(&self, query: &str) -> Vec<Group> {
        let words: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(String::from)
            .collect();
        let fits = |texts: &[&str]| {
            let all = texts.join(" ").to_lowercase();
            words.iter().all(|w| all.contains(w))
        };
        let mut rows = Vec::new();
        for (i, f) in self.list().iter().enumerate() {
            if fits(&[&f.name, &f.title(), &f.about()]) {
                rows.extend(self.feature_row(i, '\u{E74C}', true));
            }
        }
        let mut groups = vec![Group::new("Features", rows)];
        if let Some(extras) = &self.extras {
            let rows = extras.iter().enumerate().filter_map(|(i, e)| {
                let (t, a) = extra_words(&e.name);
                fits(&[&e.name, &t, &a]).then(|| self.extra_row(i, e))
            });
            groups.push(Group::new("Languages and tools", rows.take(60).collect()));
        }
        groups.retain(|g| !g.rows.is_empty());
        if groups.is_empty() {
            groups.push(Group::new("", Vec::new()).about("Nothing is called that."));
        }
        groups
    }

    fn extras_group(&self) -> Group {
        let Some(extras) = &self.extras else {
            let row = Row::new(
                '\u{E82D}',
                "Languages, tools and more",
                "Windows shows an administrator what there is",
            );
            let row = match self.doing {
                None => row.with(vec![button("Show them", SHOW)]),
                Some(_) => row,
            };
            return Group::new("That can be added", vec![row]);
        };
        let rows: Vec<Row> = extras
            .iter()
            .enumerate()
            .filter(|(_, e)| usual_extra(e))
            .map(|(i, e)| self.extra_row(i, e))
            .collect();
        let about = format!(
            "Adding one downloads it from Microsoft. There are {} more: type a language or \
             \"rsat\" above.",
            extras.len() - rows.len()
        );
        Group::new("That can be added", rows).about(about)
    }
}

impl Source for FeaturesPage {
    fn refresh(&mut self) {
        self.worker.run(|r| r.send(Msg::Features(read_features())));
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    // The extras take a click of the user's and a prompt of Windows': they are kept.
    fn busy(&self) -> bool {
        self.doing.is_some() || self.restart || self.extras.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        let about = "Parts of Windows that are off until somebody needs them. Turning one on \
                     or off needs an administrator; some finish when Windows restarts.";
        let mut groups = vec![Group::new("", self.top()).about(about)];
        match &self.features {
            None => {
                let row = Row::new('\u{E895}', "Reading\u{2026}", "");
                groups.push(Group::new("", vec![row]));
                return groups;
            }
            Some(Err(e)) => {
                let row = Row::new('\u{E783}', "Windows doesn't say what there is", e.clone());
                groups.push(Group::new("", vec![row.tone(Tone::Danger)]));
            }
            Some(Ok(_)) => {}
        }
        let query = self.find.get(0).trim().to_string();
        if !query.is_empty() {
            groups.extend(self.found(&query));
            return groups;
        }
        for t in &TOPICS {
            let names = t.features.iter().filter_map(|k| self.at(k.0));
            let rows: Vec<Row> = names
                .flat_map(|i| self.feature_row(i, t.glyph, false))
                .collect();
            if !rows.is_empty() {
                groups.push(Group::new(t.title, rows));
            }
        }
        groups.push(self.extras_group());
        let rest: Vec<usize> = (0..self.list().len())
            .filter(|i| {
                let f = &self.list()[*i];
                let shown = TOPICS.iter().flat_map(|t| t.features);
                parent(&f.name).is_none() && !shown.map(|k| k.0).any(|n| n == f.name)
            })
            .collect();
        if !rest.is_empty() {
            let label = if self.all { "Hide them" } else { "Show them" };
            let mut rows = vec![
                Row::new(
                    '\u{E9E9}',
                    format!("{} rare ones", rest.len()),
                    "Web server, message queues and others few people need",
                )
                .with(vec![button(label, ALL)]),
            ];
            if self.all {
                rows.extend(
                    rest.into_iter()
                        .flat_map(|i| self.feature_row(i, '\u{E968}', false)),
                );
            }
            groups.push(Group::new("Others", rows));
        }
        groups
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.find.focus = (id == FIND).then_some(0);
        match id {
            FIND => {}
            CLEAR => self.find.clear(),
            ALL => self.all = !self.all,
            SHOW => {
                if self.doing.is_none() {
                    self.doing = Some(("Reading what can be added".into(), 0));
                    self.worker.then(|r| {
                        let mut v = Vec::new();
                        let end = elevate::ask("features", |l| {
                            if let Some((on, name)) = l.split_once(' ') {
                                v.push(Extra {
                                    name: name.into(),
                                    on: on == "1",
                                });
                            }
                        });
                        r.send(Msg::Extras(end.map(|()| v)));
                    });
                }
            }
            RESTART => {
                if self.armed.click(id, win) {
                    let e = session::restart().err()?;
                    return Some((format!("Can't restart: {}", e.message()), true));
                }
            }
            id if id >= EXTRA => {
                let e = self.extras.as_ref()?.get(id - EXTRA)?;
                let (name, on) = (e.name.clone(), !e.on);
                // What was removed has to be downloaded again.
                if on || self.armed.click(id, win) {
                    let title = extra_words(&name).0;
                    return self.change(false, name, title, on);
                }
            }
            id if id >= PARTS => {
                let name = self.list().get(id - PARTS)?.name.clone();
                self.open = (self.open.as_ref() != Some(&name)).then_some(name);
            }
            id => {
                let f = self.list().get(id.checked_sub(SWITCH)?)?;
                let (name, title, on) = (f.name.clone(), f.title(), !f.on);
                if on && f.unsafe_on() && !self.armed.click(id, win) {
                    let text = format!("{title} isn't safe. Click again to turn it on anyway.");
                    return Some((text, true));
                }
                return self.change(true, name, title, on);
            }
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.find.typed(c) {
            Typed::Nothing => None,
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.find.pasted(text);
    }
}

// --- As an administrator ---------------------------------------------------------------------

pub fn command(what: &str, args: &[&str], t: &mut Teller) -> Result<(), String> {
    let wrong = || "Settings doesn't know how to do that".to_string();
    let text = |e: crow_win32::Error| e.message();
    if what == "features" {
        for c in Session::open()
            .and_then(|s| s.capabilities())
            .map_err(text)?
        {
            t.say(&format!("{} {}", c.state.is_on() as u32, c.name));
        }
        return Ok(());
    }
    let [name, to] = args else {
        return Err(wrong());
    };
    let name = unword(name).ok_or_else(wrong)?;
    let on = *to == "on";
    let s = Session::open().map_err(text)?;
    // Only what there is.
    let all = match what {
        "feature" => s.features(),
        _ => s.capabilities(),
    }
    .map_err(text)?;
    let there = all.iter().find(|f| f.name == name).ok_or_else(wrong)?;
    if there.state == if on { State::On } else { State::Off } {
        return Ok(());
    }
    let mut step = |n: u32| t.say(&n.to_string());
    let restart = match what {
        "feature" => s.set_feature(&name, on, &mut step),
        _ => s.set_capability(&name, on, &mut step),
    }
    .map_err(text)?;
    if restart {
        t.say("restart");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extras_have_names() {
        assert_eq!(extra_words("OpenSSH.Server~~~~0.0.1.0").0, "OpenSSH server");
        assert_eq!(
            extra_words("Rsat.Dns.Tools~~~~0.0.1.0").0,
            "RSAT: Dns".to_string()
        );
        let (lang, what) = extra_words("Language.Speech~~~en-US~0.0.1.0");
        assert!(lang.contains("English"), "{lang}");
        assert_eq!(what, "Speech recognition");
        let fonts = extra_words("Language.Fonts.Jpan~~~und-JPAN~0.0.1.0").0;
        assert!(!fonts.is_empty());
        assert_eq!(
            extra_words("Microsoft.Windows.Wifi.Client.Intel.Netwtw10~~~~0.0.1.0").0,
            "Driver: Intel Netwtw10"
        );
        assert!(hidden_extra("ServerCoreFonts.NonCritical~~~~"));
    }

    #[test]
    fn the_tree_has_no_loops() {
        for k in TOPICS.iter().flat_map(|t| t.features).chain(&RARE) {
            if let Some(p) = parent(k.0) {
                assert!(parent(p).is_none(), "{} in {p}", k.0);
            }
        }
        assert_eq!(parent("IIS-ASPNET45"), Some("IIS-WebServerRole"));
        assert_eq!(parent("IIS-WebServerRole"), None);
        assert_eq!(parent("WCF-TCP-Activation45"), Some("NetFx4-AdvSrvs"));
    }

    #[test]
    fn only_known_orders_are_taken() {
        let mut t = Teller::open("nobody");
        assert!(command("feature", &["zz", "on"], &mut t).is_err());
        assert!(command("feature", &[], &mut t).is_err());
    }
}
