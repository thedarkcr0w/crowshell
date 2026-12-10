//! All there is to know of this PC in a text file, as Windows' msinfo32 writes: for whoever
//! helps with it. Only reads. Environment variables are left out: programs keep secrets there.

use crow_win32::hw::{firmware, smbios};
use crow_win32::{
    adapters, devices, disks, installed, printers, procs, services, sound, startup, sysinfo,
};

use crate::backup::size_text;
use crate::{computer_page, rating_page};

/// A part of the report: its title, and lines of a name and what it is.
struct Part(&'static str, Vec<(String, String)>);

fn line(name: &str, what: impl Into<String>) -> (String, String) {
    (name.into(), what.into())
}

fn joined<T: ToString>(v: &[T]) -> String {
    v.iter().map(T::to_string).collect::<Vec<_>>().join(", ")
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

/// Reads all of it. Takes seconds: worker threads only, with COM.
pub fn read() -> String {
    let mut parts = vec![windows(), hardware()];
    if let Some(r) = rating_page::rated() {
        let s = r.scores;
        let score = |v: Option<f32>| v.map_or("not rated".into(), |v| format!("{v:.1}"));
        parts.push(Part(
            "Experience Index",
            vec![
                line("Base score", format!("{:.1}", s.base())),
                line("Processor", score(Some(s.processor))),
                line("Memory", score(Some(s.memory))),
                line("Graphics", score(s.graphics)),
                line("Gaming graphics", score(s.gaming)),
                line("Primary hard disk", score(Some(s.disk))),
            ],
        ));
    }
    parts.extend([
        memory(),
        Part(
            "Displays",
            sysinfo::displays()
                .into_iter()
                .map(|d| {
                    let what = format!(
                        "{} x {}, {:.0} Hz, {}%, {}",
                        d.width, d.height, d.hz, d.scale, d.connection
                    );
                    (d.name, what)
                })
                .collect(),
        ),
        drives(),
        network(),
        Part(
            "Sound",
            sound::devices()
                .unwrap_or_default()
                .into_iter()
                .map(|d| {
                    let kind = if d.output { "output" } else { "input" };
                    let usual = if d.default { ", the usual one" } else { "" };
                    let format = d.format.map_or(String::new(), |f| format!(", {f}"));
                    (d.name, format!("{kind}{usual}{format}"))
                })
                .collect(),
        ),
        Part(
            "Printers",
            printers::list()
                .unwrap_or_default()
                .into_iter()
                .map(|p| (p.name, format!("{} on {}", p.driver, p.port)))
                .collect(),
        ),
        with_problems(),
        Part(
            "Starts at sign-in",
            startup::list()
                .into_iter()
                .filter(|e| e.enabled)
                .map(|e| (e.name, e.command))
                .collect(),
        ),
        Part(
            "Services that run",
            services::list()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| s.state == services::State::Running)
                .map(|s| (s.display, s.name))
                .collect(),
        ),
        programs(),
        all_devices(),
    ]);
    let now = crow_win32::clock::now();
    let when = format!(
        "{} {}",
        String::from_utf16_lossy(&now.date_short()),
        String::from_utf16_lossy(&now.time_short())
    );
    let head = format!("{}, {when}", sysinfo::device_name());
    text(&head, &parts)
}

/// Lines the report's parts up (pure; unit tested).
fn text(head: &str, parts: &[Part]) -> String {
    let mut s = format!("{head}\r\n");
    for Part(title, lines) in parts {
        s.push_str(&format!("\r\n[{title}]\r\n"));
        if lines.is_empty() {
            s.push_str("(none)\r\n");
        }
        let longest = lines.iter().map(|l| l.0.chars().count()).max().unwrap_or(0);
        let w = longest.min(40);
        for (name, what) in lines {
            let name = name.trim();
            s.push_str(format!("{name:<w$}  {what}").trim_end());
            s.push_str("\r\n");
        }
    }
    s
}

fn windows() -> Part {
    use crow_win32::computer::{self, Group, Start};
    let os = sysinfo::os();
    let mut v = vec![
        line("Windows", format!("{} {}", os.name, os.version)),
        line("Build", os.build),
        line("PC name", sysinfo::device_name()),
    ];
    v.push(match computer::group() {
        Group::Domain(d) => line("Domain", d),
        Group::Workgroup(g) => line("Workgroup", g),
        Group::Unknown => line("Workgroup", "Windows doesn't say"),
    });
    v.extend(computer_page::installed().map(|d| line("Installed on", d)));
    v.extend(computer_page::product_id().map(|p| line("Product ID", p)));
    v.extend(computer_page::activation().map(|(_, t)| line("Activation", t)));
    let up = crate::uptime_text(procs::uptime_ms());
    v.push(line("On for", up));
    v.push(line(
        "Started",
        match computer::started() {
            Start::Normal => "normally",
            Start::Safe => "in safe mode",
            Start::SafeWithNetwork => "in safe mode with network",
        },
    ));
    Part("Windows", v)
}

fn hardware() -> Part {
    let c = sysinfo::cpu();
    let mut v = vec![
        line("Processor", c.name),
        line(
            "Cores",
            format!("{} cores, {} logical processors", c.cores, c.threads),
        ),
        line("Memory", size_text(sysinfo::installed_memory())),
    ];
    for g in sysinfo::gpus() {
        let what = format!("{}, {} of its own memory", g.name, size_text(g.vram));
        v.push(line("Graphics", what));
    }
    if let Some(b) = smbios::read() {
        let board = format!("{} {} {}", b.board_maker, b.board, b.board_version);
        v.push(line("Board", board.trim()));
        let bios = format!("{} {}, {}", b.bios_vendor, b.bios_version, b.bios_date);
        v.push(line("Firmware", bios));
    }
    let f = firmware::read();
    v.extend(
        f.uefi
            .map(|u| line("Starts by", if u { "UEFI" } else { "BIOS" })),
    );
    v.extend(f.secure_boot.map(|s| line("Secure Boot", yes(s))));
    v.push(line("TPM", f.tpm.unwrap_or("none")));
    v.push(line("Virtualization", yes(f.virtualization)));
    Part("Hardware", v)
}

fn memory() -> Part {
    let mut v: Vec<(String, String)> = Vec::new();
    let modules = smbios::read().map(|b| b.modules).unwrap_or_default();
    // Slots with nothing in them are left out.
    for m in modules.into_iter().filter(|m| m.size > 0) {
        let speed = m.configured.or(m.speed);
        let speed = speed.map_or(String::new(), |s| format!(", {s} MT/s"));
        v.push((
            m.slot,
            format!(
                "{} {}{speed}, {} {}",
                size_text(m.size),
                m.kind,
                m.maker,
                m.part
            ),
        ));
    }
    if let Some(m) = procs::memory() {
        v.push(line("Usable", size_text(m.total)));
        v.push(line("Available", size_text(m.available)));
    }
    Part("Memory", v)
}

fn drives() -> Part {
    let mut v = Vec::new();
    for d in disks::list() {
        v.push((
            format!("Disk {}", d.number),
            format!("{}, {}, {}", d.name, size_text(d.size), d.bus),
        ));
        for p in d.parts.iter().filter_map(|p| p.volume.as_ref()) {
            let name = match p.letter() {
                Some(l) => format!("  {l}:"),
                None => "  (no letter)".into(),
            };
            let what = format!(
                "{} {}, {} free of {}",
                p.label,
                p.fs,
                size_text(p.free),
                size_text(p.total)
            );
            v.push((name, what.trim().to_string()));
        }
    }
    Part("Drives", v)
}

fn network() -> Part {
    let mut v = Vec::new();
    for a in adapters::list() {
        let state = if a.up { "connected" } else { "not connected" };
        let ip = match a.ipv4.is_empty() {
            true => String::new(),
            false => format!(", {}", joined(&a.ipv4)),
        };
        v.push((a.name, format!("{}, {state}{ip}", a.description)));
    }
    Part("Network", v)
}

fn with_problems() -> Part {
    let list = devices::list(false).unwrap_or_default();
    let v = list.into_iter().filter_map(|d| match d.state {
        devices::State::Problem(code) => {
            let what = format!("code {code}: {}", devices::problem_text(code).0);
            Some((d.name, what))
        }
        devices::State::Disabled => Some((d.name, "turned off".to_string())),
        _ => None,
    });
    Part("Devices with a problem, or turned off", v.collect())
}

fn all_devices() -> Part {
    let list = devices::list(false).unwrap_or_default();
    let shown = list.into_iter().filter(|d| !d.hidden);
    Part("Devices", shown.map(|d| (d.name, d.class.name)).collect())
}

fn programs() -> Part {
    let list = installed::list();
    let v = list.into_iter().map(|p| {
        let what = format!("{} {}", p.version, p.publisher);
        (p.name, what.trim().to_string())
    });
    Part("Programs", v.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_up() {
        let parts = [
            Part("One", vec![line("a", "1"), line("long", "2")]),
            Part("Two", Vec::new()),
        ];
        assert_eq!(
            text("PC", &parts),
            "PC\r\n\r\n[One]\r\na     1\r\nlong  2\r\n\r\n[Two]\r\n(none)\r\n"
        );
    }

    /// Reads all of this PC (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_this_pc() {
        let _com = crow_win32::com::init_mta();
        println!("{}", read());
    }
}
