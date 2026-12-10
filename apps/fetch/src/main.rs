//! crowfetch: this PC at a glance, printed in the terminal. CrowShell's own design: a crow drawn
//! from half blocks in the accent gradient, a summary of the system beside it, usage as
//! segmented bars, and the palette as dots.
//!
//! `crowfetch` prints everything; `--no-logo` leaves the crow out; `--private` leaves out
//! whose PC it is and its address, for pictures to show around; `NO_COLOR` (or `--plain`) prints
//! without colors.

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

use std::fmt::Write as _;

use crow_win32::{adapters, files, installed, personalize, procs, sysinfo};

/// The crow, one character per pixel ('#' set, '.' clear). Two pixel rows make one text row
/// (half blocks), so it prints 12 rows tall and 36 columns wide.
const CROW: [&str; 24] = [
    "......................######........",
    "....................##########......",
    "...................############.....",
    "..................#####..#######....",
    "..................##################",
    "..................################..",
    "..................#############.....",
    ".................############.......",
    "................############........",
    "..............###############.......",
    "............#################.......",
    "..........###################.......",
    "........######.#############........",
    "......######..##############........",
    "....######...##############.........",
    "...######...##############..........",
    "..######...##############...........",
    ".######...#############.............",
    "######...#############..............",
    "####....############................",
    "##.........########.................",
    "............#....#..................",
    "............#....#..................",
    "...........##...##..................",
];

type Rgb = (u8, u8, u8);

struct Style {
    color: bool,
    accent: Rgb,
    second: Rgb,
}

impl Style {
    fn fg(&self, c: Rgb) -> String {
        if self.color {
            format!("\x1b[38;2;{};{};{}m", c.0, c.1, c.2)
        } else {
            String::new()
        }
    }

    fn bold(&self) -> &'static str {
        if self.color { "\x1b[1m" } else { "" }
    }

    fn dim(&self) -> &'static str {
        if self.color { "\x1b[2m" } else { "" }
    }

    fn reset(&self) -> &'static str {
        if self.color { "\x1b[0m" } else { "" }
    }

    /// The accent gradient at `t` in 0..=1.
    fn gradient(&self, t: f32) -> Rgb {
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)) as u8;
        (
            mix(self.accent.0, self.second.0),
            mix(self.accent.1, self.second.1),
            mix(self.accent.2, self.second.2),
        )
    }
}

/// The crow as text rows (without colors), each `CROW[0].len()` columns wide.
fn crow_rows() -> Vec<String> {
    let px = |r: usize, c: usize| CROW.get(r).and_then(|l| l.as_bytes().get(c)) == Some(&b'#');
    (0..CROW.len().div_ceil(2))
        .map(|row| {
            (0..CROW[0].len())
                .map(|c| match (px(row * 2, c), px(row * 2 + 1, c)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                })
                .collect()
        })
        .collect()
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn size_text(bytes: u64) -> String {
    let g = gib(bytes);
    if g >= 1024.0 {
        format!("{:.1} TiB", g / 1024.0)
    } else {
        format!("{g:.1} GiB")
    }
}

/// A segmented usage bar: `cells` segments, the used share filled.
fn bar(s: &Style, used: f64, cells: usize) -> String {
    let filled = ((used.clamp(0.0, 1.0) * cells as f64).round() as usize).min(cells);
    let color = if used >= 0.9 {
        (255, 69, 58)
    } else if used >= 0.75 {
        (255, 179, 64)
    } else {
        s.accent
    };
    format!(
        "{}{}{}{}{}",
        s.fg(color),
        "▰".repeat(filled),
        s.dim(),
        "▱".repeat(cells - filled),
        s.reset()
    )
}

fn uptime_text(ms: u64) -> String {
    let mins = ms / 60_000;
    let (d, h, m) = (mins / 1440, mins / 60 % 24, mins % 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m} min"),
        _ => format!("{d} d {h} h {m} min"),
    }
}

/// The shell that started us (our parent process), and the terminal around it.
fn shell_and_terminal() -> (String, String) {
    let list = procs::snapshot().unwrap_or_default();
    let me = crow_win32::process::current_pid();
    let parent_of = |pid: u32| list.iter().find(|e| e.pid == pid).map(|e| e.parent);
    let exe_of = |pid: u32| {
        list.iter()
            .find(|e| e.pid == pid)
            .map(|e| e.exe.to_lowercase())
    };
    let shell_pid = parent_of(me).unwrap_or(0);
    let shell = match exe_of(shell_pid).as_deref() {
        Some("pwsh.exe") => "PowerShell 7".to_string(),
        Some("powershell.exe") => "Windows PowerShell 5.1".to_string(),
        Some("cmd.exe") => "Command Prompt".to_string(),
        Some("nu.exe") => "Nushell".to_string(),
        Some(e) if e.starts_with("bash") => "Bash".to_string(),
        Some(e) => e.trim_end_matches(".exe").to_string(),
        None => "unknown".to_string(),
    };
    let terminal = if std::env::var_os("CROWSHELL_TERMINAL").is_some() {
        "CrowShell Terminal".to_string()
    } else if std::env::var_os("WT_SESSION").is_some() {
        "Windows Terminal".to_string()
    } else if let Ok(t) = std::env::var("TERM_PROGRAM") {
        t
    } else {
        match parent_of(shell_pid).and_then(exe_of).as_deref() {
            Some("explorer.exe") | None => "Console Host".to_string(),
            Some(e) => e.trim_end_matches(".exe").to_string(),
        }
    };
    (shell, terminal)
}

fn info_lines(s: &Style) -> Vec<String> {
    let label = |name: &str| format!("{}{}{:<9}{} ", s.fg(s.accent), s.bold(), name, s.reset());
    let mut out = Vec::new();
    let private = std::env::args().any(|a| a == "--private");
    let (user, host) = if private {
        ("crow".to_string(), "nest".to_string())
    } else {
        (
            std::env::var("USERNAME").unwrap_or_else(|_| "user".into()),
            sysinfo::device_name(),
        )
    };
    out.push(format!(
        "{}{}{user}{}{}@{}{}{host}{}",
        s.bold(),
        s.fg(s.accent),
        s.reset(),
        s.dim(),
        s.reset(),
        s.fg(s.second),
        s.reset()
    ));
    let width = user.chars().count() + 1 + host.chars().count();
    out.push(format!("{}{}{}", s.dim(), "─".repeat(width), s.reset()));

    let os = sysinfo::os();
    let mut os_text = os.name.clone();
    if !os.version.is_empty() {
        let _ = write!(os_text, " {}", os.version);
    }
    if !os.build.is_empty() {
        let _ = write!(os_text, "  {}build {}{}", s.dim(), os.build, s.reset());
    }
    out.push(format!("{}{os_text}", label("OS")));

    let board = sysinfo::board();
    let host_text = if board.system.trim().is_empty() {
        board.board.clone()
    } else {
        board.system.clone()
    };
    if !host_text.trim().is_empty() {
        out.push(format!("{}{}", label("Host"), host_text.trim()));
    }
    out.push(format!(
        "{}{}",
        label("Uptime"),
        uptime_text(procs::uptime_ms())
    ));
    out.push(format!(
        "{}{} programs",
        label("Packages"),
        installed::list().len()
    ));
    let (shell, terminal) = shell_and_terminal();
    out.push(format!("{}{shell}", label("Shell")));
    out.push(format!("{}CrowShell", label("Desktop")));
    out.push(format!("{}{terminal}", label("Terminal")));
    let theme = personalize::theme();
    let mut theme_text = if theme.apps_light { "Light" } else { "Dark" }.to_string();
    if let Some((r, g, b)) = theme.accent {
        let _ = write!(
            theme_text,
            "  {}●{} #{r:02X}{g:02X}{b:02X}",
            s.fg((r, g, b)),
            s.reset()
        );
    }
    out.push(format!("{}{theme_text}", label("Theme")));
    let displays: Vec<String> = sysinfo::displays()
        .iter()
        .map(|d| format!("{}×{} @ {:.0} Hz", d.width, d.height, d.hz))
        .collect();
    if !displays.is_empty() {
        out.push(format!("{}{}", label("Display"), displays.join(", ")));
    }
    let cpu = sysinfo::cpu();
    let mut cpu_text = format!("{} ({}C/{}T)", cpu.name.trim(), cpu.cores, cpu.threads);
    if let Some(mhz) = cpu.mhz {
        let _ = write!(cpu_text, " @ {:.1} GHz", mhz as f64 / 1000.0);
    }
    out.push(format!("{}{cpu_text}", label("CPU")));
    for g in sysinfo::gpus().iter().filter(|g| g.vendor != 0x1414) {
        let mut t = g.name.trim().to_string();
        if g.vram > 0 {
            let _ = write!(t, " ({:.0} GiB)", gib(g.vram));
        }
        out.push(format!("{}{t}", label("GPU")));
    }
    match procs::memory() {
        Some(m) if m.total > 0 => {
            let used = m.total.saturating_sub(m.available);
            let share = used as f64 / m.total as f64;
            out.push(format!(
                "{}{} {:.1} / {:.1} GiB {}({:.0}%){}",
                label("Memory"),
                bar(s, share, 10),
                gib(used),
                gib(m.total),
                s.dim(),
                share * 100.0,
                s.reset()
            ));
        }
        _ => out.push(format!("{}unavailable", label("Memory"))),
    }
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    match files::free_space(&format!("{system_drive}\\")) {
        Some((free, total)) if total > 0 => {
            let used = total.saturating_sub(free);
            let share = used as f64 / total as f64;
            out.push(format!(
                "{}{} {} / {} {}({:.0}%){}",
                label(&format!("Disk {system_drive}")),
                bar(s, share, 10),
                size_text(used),
                size_text(total),
                s.dim(),
                share * 100.0,
                s.reset()
            ));
        }
        _ => out.push(format!(
            "{}unavailable",
            label(&format!("Disk {system_drive}"))
        )),
    }
    if let Some(a) = adapters::list().iter().find(|a| {
        !private
            && a.up
            && !a.ipv4.is_empty()
            && !a.gateways.is_empty()
            && !matches!(a.kind, adapters::Kind::Loopback | adapters::Kind::Tunnel)
    }) {
        out.push(format!(
            "{}{} {}({}){}",
            label("Local IP"),
            a.ipv4[0],
            s.dim(),
            a.name,
            s.reset()
        ));
    }
    out.push(String::new());
    if s.color {
        let normal = [
            (60, 60, 67),
            (255, 69, 58),
            (48, 209, 88),
            (255, 214, 10),
            (10, 132, 255),
            (191, 90, 242),
            (100, 210, 255),
            (235, 235, 245),
        ];
        let line: String = normal
            .iter()
            .map(|&c| format!("{}● ", s.fg(c)))
            .collect::<String>();
        out.push(format!("{line}{}", s.reset()));
    }
    out
}

/// A dark accent lifted toward white so labels stay readable on a dark background.
fn readable(c: Rgb) -> Rgb {
    let lum = (0.2126 * c.0 as f32 + 0.7152 * c.1 as f32 + 0.0722 * c.2 as f32) / 255.0;
    if lum >= 0.45 {
        return c;
    }
    let lift = |v: u8| (v as f32 + (255.0 - v as f32) * 0.4) as u8;
    (lift(c.0), lift(c.1), lift(c.2))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("usage: crowfetch [--no-logo] [--plain] [--private]");
        return;
    }
    let color = std::env::var_os("NO_COLOR").is_none() && !args.iter().any(|a| a == "--plain");
    if color {
        crow_win32::console::enable_vt();
    }
    let accent = readable(personalize::theme().accent.unwrap_or((10, 132, 255)));
    let s = Style {
        color,
        accent,
        second: (191, 90, 242),
    };
    let info = info_lines(&s);
    let logo = if args.iter().any(|a| a == "--no-logo") {
        Vec::new()
    } else {
        crow_rows()
    };
    let logo_w = CROW[0].len();
    let rows = logo.len().max(info.len());
    let mut out = String::from("\n");
    for i in 0..rows {
        out.push_str("  ");
        if !logo.is_empty() {
            match logo.get(i) {
                Some(l) => {
                    let t = i as f32 / logo.len().max(2).saturating_sub(1) as f32;
                    let _ = write!(out, "{}{l}{}", s.fg(s.gradient(t)), s.reset());
                }
                None => out.push_str(&" ".repeat(logo_w)),
            }
            out.push_str("   ");
        }
        if let Some(line) = info.get(i) {
            out.push_str(line);
        }
        out.push('\n');
    }
    print!("{out}");
}
