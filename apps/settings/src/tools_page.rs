//! Settings > Windows tools: what Control Panel had that few people need and CrowShell has
//! nothing of its own for. They are programs of System32, control panels and consoles that
//! run without Explorer; where CrowShell has the same, the row opens that.

use std::path::Path;

use crow_win32::{Win, elevated, filesapp, shell};

use crate::page::{Armed, Form, Group, Note, Row, Source, Typed, Worker, button};

/// What a tool is.
#[derive(Clone, Copy)]
enum Tool {
    /// A program of System32, and what it is told.
    Program(&'static str, &'static str),
    /// A control panel of System32.
    Panel(&'static str),
    /// A console of System32.
    Console(&'static str),
    /// CrowShell's Manage, or another program of its, on one of its pages.
    Ours(&'static str, &'static str),
    /// A section of Settings.
    Section(usize),
    /// Another edition of Windows, by the key typed in the row: `changepk.exe /ProductKey`.
    /// Without one it opens Windows' Settings (its "Change product key"), which needs Explorer.
    Edition,
}

struct Entry {
    group: usize,
    glyph: char,
    title: &'static str,
    sub: &'static str,
    tool: Tool,
}

const fn entry(
    group: usize,
    glyph: char,
    title: &'static str,
    sub: &'static str,
    tool: Tool,
) -> Entry {
    Entry {
        group,
        glyph,
        title,
        sub,
        tool,
    }
}

const GROUPS: [&str; 5] = [
    "CrowShell's own",
    "Looking after Windows",
    "Connections and old devices",
    "Security",
    "For companies and developers",
];

const MANAGE: &str = "crowshell-manage.exe";

#[rustfmt::skip]
const TOOLS: [Entry; 31] = [
    entry(0, '\u{E9F9}', "Tasks", "Task Manager, what runs and what it uses", Tool::Ours("crowshell-tasks.exe", "")),
    entry(0, '\u{E9F5}', "Services", "All of Windows' services", Tool::Ours("crowshell-tasks.exe", "services")),
    entry(0, '\u{E772}', "Devices", "Device Manager", Tool::Ours(MANAGE, "devices")),
    entry(0, '\u{E7BA}', "Events", "Crashes, and what Windows writes down; reliability history", Tool::Ours(MANAGE, "events")),
    entry(0, '\u{E823}', "Scheduled tasks", "What runs by itself", Tool::Ours(MANAGE, "tasks")),
    entry(0, '\u{EDA2}', "Disks", "Partitions, letters, health", Tool::Ours(MANAGE, "disks")),
    entry(0, '\u{E9E9}', "Registry", "Where Windows keeps its settings", Tool::Ours(MANAGE, "registry")),
    entry(0, '\u{E90F}', "Find and fix problems", "Sound, network, printing, updates", Tool::Section(crate::SEC_TROUBLE)),

    entry(1, '\u{E90F}', "Maintenance, now", "What Windows does at night: updates, scans, tidying up", Tool::Program("MSchedExe.exe", "Start")),
    entry(1, '\u{E90F}', "Stop the maintenance", "When it is in the way", Tool::Program("MSchedExe.exe", "Stop")),
    entry(1, '\u{E9D9}', "Performance Monitor", "Every counter of Windows', as a graph", Tool::Program("perfmon.exe", "/sys")),
    entry(1, '\u{E9D9}', "System health report", "Watches the PC for a minute, then says what is wrong", Tool::Program("perfmon.exe", "/report")),
    entry(1, '\u{E7C8}', "Steps Recorder", "Notes what you click, to show somebody", Tool::Program("psr.exe", "")),
    entry(1, '\u{E8F1}', "DirectX", "What the graphics card and sound can do", Tool::Program("dxdiag.exe", "")),
    entry(1, '\u{E896}', "Malicious software removal", "Microsoft's monthly scan, on demand", Tool::Program("MRT.exe", "")),
    entry(1, '\u{E719}', "Another edition of Windows", "From Home to Pro, with a key", Tool::Edition),

    entry(2, '\u{E717}', "Phone and modem", "Dialing rules", Tool::Panel("telephon.cpl")),
    entry(2, '\u{E702}', "Files by Bluetooth", "Send or receive one", Tool::Program("fsquirt.exe", "")),
    entry(2, '\u{EDA2}', "iSCSI", "Drives on the network that look like your own", Tool::Program("iscsicpl.exe", "")),
    entry(2, '\u{E895}', "Offline files", "A company's folders, kept in step", Tool::Program("mobsync.exe", "")),
    entry(2, '\u{E790}', "Colors of scanners and printers", "Their profiles; a display's are on its page", Tool::Program("colorcpl.exe", "")),
    entry(2, '\u{E8C1}', "Your own characters", "Draw letters that no font has", Tool::Program("eudcedit.exe", "")),

    entry(3, '\u{E8D7}', "Password reset disk", "A USB stick that lets you in when you forgot it", Tool::Program("rundll32.exe", "keymgr.dll,PRShowSaveWizardExW")),
    entry(3, '\u{E8D7}', "Back up encrypted files' keys", "Of files encrypted one by one (EFS)", Tool::Program("rekeywiz.exe", "")),
    entry(3, '\u{E72E}', "Security rules of this PC", "Passwords, rights, what is written down", Tool::Console("secpol.msc")),
    entry(3, '\u{E83D}', "Certificates of everybody here", "Yours are under Saved passwords", Tool::Console("certlm.msc")),

    entry(4, '\u{E713}', "Group policies", "Rules that overrule all settings", Tool::Console("gpedit.msc")),
    entry(4, '\u{F158}', "Data sources (ODBC)", "Databases that programs use", Tool::Program("odbcad32.exe", "")),
    entry(4, '\u{E912}', "Component services", "COM+, DCOM", Tool::Console("comexp.msc")),
    entry(4, '\u{E8A5}', "Remote Assistance", "Somebody sees your screen, and helps", Tool::Section(crate::SEC_REMOTE)),
    entry(4, '\u{E943}', "For developers", "Developer mode, long paths, sudo", Tool::Section(crate::SEC_DEVELOPER)),
];

impl Tool {
    /// Whether it opens in a window of Explorer's: Sync Center (`mobsync.exe` asks Control
    /// Panel for "Microsoft.SyncCenter"), which without Explorer starts it, or shows nothing.
    fn needs_explorer(self) -> bool {
        matches!(self, Tool::Program("mobsync.exe", _))
    }

    /// Whether this Windows has it.
    fn there(self) -> bool {
        match self {
            Tool::Edition => Path::new(&elevated::system32(CHANGEPK)).is_file(),
            Tool::Program(f, _) | Tool::Panel(f) | Tool::Console(f) => {
                Path::new(&elevated::system32(f)).is_file()
            }
            Tool::Ours(f, _) => filesapp::companion(f).is_some(),
            Tool::Section(_) => true,
        }
    }
}

const CHANGEPK: &str = "changepk.exe";
/// The text box for the key.
const KEY_BOX: usize = 1000;

/// A product key as Windows writes them, "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX", in capitals: what
/// may go on a command line. (Pure; unit tested.)
fn product_key(typed: &str) -> Option<String> {
    let key = typed.trim().to_ascii_uppercase();
    let groups: Vec<&str> = key.split('-').collect();
    let fits = groups.len() == 5
        && groups
            .iter()
            .all(|g| g.len() == 5 && g.bytes().all(|b| b.is_ascii_alphanumeric()));
    fits.then_some(key)
}

pub struct ToolsPage {
    worker: Worker<Note>,
    /// The key of another edition.
    key: Form<1>,
    there: Vec<bool>,
    /// Explorer runs, for what opens only in its windows.
    explorer: bool,
    /// Upgrading restarts the PC: it takes a second click.
    armed: Armed,
}

/// Tool `i`'s row: what opens only with Explorer says so where Explorer doesn't run, and has
/// no button that would start it. (Pure; unit tested.)
fn row(i: usize, t: &Entry, explorer: bool, key: &Form<1>, armed: &Armed) -> Row {
    if let Tool::Edition = t.tool {
        let field = key.field(0, "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX", KEY_BOX, 250.0);
        return Row::new(t.glyph, t.title, t.sub)
            .field(field)
            .with(vec![armed.button("Upgrade", i)]);
    }
    if t.tool.needs_explorer() && !explorer {
        let why = "Windows' Sync Center opens only with Explorer (Win+X, \"Bring Windows' \
                   desktop back\")";
        return Row::new(t.glyph, t.title, t.sub).detail(why);
    }
    let label = match t.tool {
        Tool::Program("MSchedExe.exe", "Start") => "Start",
        Tool::Program("MSchedExe.exe", _) => "Stop",
        _ => "Open",
    };
    Row::new(t.glyph, t.title, t.sub).with(vec![button(label, i)])
}

impl ToolsPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            worker: Worker::new(win),
            key: Form::default(),
            there: TOOLS.iter().map(|t| t.tool.there()).collect(),
            explorer: crow_win32::taskbar::primary().is_some(),
            armed: Armed::default(),
        }
    }
}

impl ToolsPage {
    fn typed_key(&self) -> Option<String> {
        product_key(self.key.get(0))
    }

    fn ask_key(&mut self) -> Note {
        self.key.focus = Some(0);
        let m = "Type the key of the other edition, as XXXXX-XXXXX-XXXXX-XXXXX-XXXXX";
        Some((m.into(), true))
    }

    /// Hands the key typed to Windows, which upgrades and restarts when it is one of another
    /// edition. Without one, says where it goes.
    /// <https://learn.microsoft.com/en-us/windows/deployment/upgrade/windows-edition-upgrades>
    fn upgrade(&mut self) -> Note {
        let Some(key) = self.typed_key() else {
            return self.ask_key();
        };
        self.key.clear();
        let e = shell::windows_own(CHANGEPK, &format!("/ProductKey {key}")).err()?;
        Some((format!("Can't start it: {}", e.message()), true))
    }
}

impl Source for ToolsPage {
    fn woke(&mut self) -> Note {
        self.worker.take().pop()?
    }

    fn groups(&mut self) -> Vec<Group> {
        let rows = |group: usize| {
            TOOLS
                .iter()
                .enumerate()
                .filter(|(i, t)| t.group == group && self.there[*i])
                .map(|(i, t)| row(i, t, self.explorer, &self.key, &self.armed))
                .collect::<Vec<_>>()
        };
        let mut out: Vec<Group> = GROUPS
            .iter()
            .enumerate()
            .map(|(i, title)| Group::new(*title, rows(i)))
            .filter(|g| !g.rows.is_empty())
            .collect();
        if let Some(g) = out.get_mut(1) {
            g.about = "These and the ones below are Windows' own windows, for what CrowShell \
                       has nothing of."
                .into();
        }
        out
    }

    fn refresh(&mut self) {
        self.explorer = crow_win32::taskbar::primary().is_some();
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.key.typed(c) {
            Typed::Nothing => None,
            // Upgrading restarts the PC: the button asks for a second click.
            Typed::Done if self.typed_key().is_some() => Some(Some((
                "Click Upgrade to go on: Windows restarts".into(),
                false,
            ))),
            Typed::Done => Some(self.ask_key()),
            _ => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.key.pasted(text);
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        if id == KEY_BOX {
            self.key.focus = Some(0);
            return None;
        }
        let note = |r: crow_win32::Result<()>| {
            let e = r.err()?;
            Some((format!("Can't open it: {}", e.message()), true))
        };
        let tool = TOOLS.get(id)?.tool;
        if tool.needs_explorer() && crow_win32::taskbar::primary().is_none() {
            self.explorer = false;
            return Some((
                "It opens only with Explorer, which doesn't run".into(),
                true,
            ));
        }
        match tool {
            Tool::Section(s) => {
                crate::go(win, s);
                None
            }
            Tool::Ours(exe, page) => crate::open_ours_with(exe, page),
            Tool::Edition if self.typed_key().is_none() => self.ask_key(),
            Tool::Edition if !self.armed.click(id, win) => {
                Some(("Windows restarts to do it: click again".into(), false))
            }
            Tool::Edition => self.upgrade(),
            Tool::Panel(f) => note(shell::control_panel(f)),
            Tool::Console(f) => note(shell::console(f)),
            Tool::Program("MSchedExe.exe", what) => {
                // It has no window, and wants an administrator.
                self.worker.then(move |r| {
                    let exe = elevated::system32("MSchedExe.exe");
                    r.send(Some(match elevated::run(&exe, what) {
                        Ok(0) if what == "Start" => {
                            ("Windows looks after itself now, unseen".into(), false)
                        }
                        Ok(0) => ("It stops".into(), false),
                        Ok(n) => (format!("It didn't work (error {n})"), true),
                        Err(e) if elevated::cancelled(&e) => ("Nothing was changed".into(), false),
                        Err(e) => (format!("It didn't work: {}", e.message()), true),
                    }));
                });
                None
            }
            // Windows' own, also where CrowShell has a page of its in their place.
            Tool::Program(f, args) => note(shell::windows_own(f, args)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_in_a_group() {
        assert!(TOOLS.iter().all(|t| t.group < GROUPS.len()));
        // Nothing here opens Windows' Settings or Explorer.
        for t in &TOOLS {
            if let Tool::Program(f, args) = t.tool {
                assert!(!f.contains("explorer") && !args.contains("ms-settings"));
            }
        }
    }

    /// Sync Center, which opens in Explorer's window, has no button where Explorer doesn't run
    /// (`mobsync.exe` would start it, and it would take the desktop back), and says why.
    #[test]
    fn what_needs_explorer_says_so() {
        let (i, sync) = TOOLS
            .iter()
            .enumerate()
            .find(|(_, t)| matches!(t.tool, Tool::Program("mobsync.exe", _)))
            .unwrap();
        let key = Form::default();
        let without = row(i, sync, false, &key, &Armed::default());
        assert!(without.buttons.is_empty());
        assert!(without.detail.contains("only with Explorer"));
        assert_eq!(row(i, sync, true, &key, &Armed::default()).buttons.len(), 1);
        // Nothing else is touched.
        let others = TOOLS
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.tool.needs_explorer());
        assert!(others.clone().count() == TOOLS.len() - 1);
        for (i, t) in others {
            let (a, b) = (
                row(i, t, false, &key, &Armed::default()),
                row(i, t, true, &key, &Armed::default()),
            );
            assert_eq!(a.buttons.len(), b.buttons.len());
        }
    }

    /// Another edition is asked for with its key, which is all that goes on the command line;
    /// without a key Windows would open its Settings, which need Explorer.
    #[test]
    fn another_edition_takes_a_key() {
        let k = "ABCDE-FGHJK-MNPQR-TVWXY-23467";
        assert_eq!(product_key(&k.to_lowercase()).as_deref(), Some(k));
        assert_eq!(product_key(&format!(" {k} ")).as_deref(), Some(k));
        for bad in [
            "",
            "ABCDE-FGHJK-MNPQR-TVWXY",
            "ABCDE-FGHJK-MNPQR-TVWXY-23467-AAAAA",
            "ABCDE-FGHJK-MNPQR-TVWXY-2346",
            "ABCDE-FGHJK-MNPQR-TVWXY-234 7",
            "ABCDE-FGHJK-MNPQR-TVWXY-234\"7",
            "ABCDE-FGHJK-MNPQR-TVWXY-23467 /NoReboot",
        ] {
            assert_eq!(product_key(bad), None, "{bad}");
        }
        let (i, t) = TOOLS
            .iter()
            .enumerate()
            .find(|(_, t)| matches!(t.tool, Tool::Edition))
            .unwrap();
        let r = row(i, t, false, &Form::default(), &Armed::default());
        assert!(r.field.is_some() && r.buttons.len() == 1);
        // Nothing runs it without a key.
        assert!(
            !TOOLS
                .iter()
                .any(|t| matches!(t.tool, Tool::Program(CHANGEPK, _)))
        );
    }

    /// Opening Color Management as programs are opened shows CrowShell's Display page: the
    /// tools are opened as they are.
    #[test]
    fn windows_tools_are_windows_own() {
        let colors = elevated::system32("colorcpl.exe");
        assert!(crow_win32::instead::stands_for_file(&colors));
        assert!(
            TOOLS
                .iter()
                .any(|t| matches!(t.tool, Tool::Program("colorcpl.exe", _)))
        );
    }
}
