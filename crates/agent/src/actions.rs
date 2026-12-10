//! What the helper may suggest: this fixed list and nothing else. A suggestion is a card in
//! the conversation that says exactly what it does; only the user's click on its button does
//! it ([`Action::run`]). Whatever a model says can at most show such a card. There are no
//! commands, nothing is deleted, nothing about security is changed. What a card says is
//! written here, not by the model.

use std::path::Path;

use crow_win32::{elevated, services, shell, sound, startup};

/// A page of one of CrowShell's programs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Page {
    /// What the model calls it.
    pub id: &'static str,
    /// What people call it.
    pub name: &'static str,
    program: &'static str,
    argument: &'static str,
}

const fn settings(id: &'static str, name: &'static str) -> Page {
    Page {
        id,
        name,
        program: "crowshell-settings.exe",
        argument: id,
    }
}

const fn manage(id: &'static str, name: &'static str, argument: &'static str) -> Page {
    Page {
        id,
        name,
        program: "crowshell-manage.exe",
        argument,
    }
}

/// The pages it may offer to open.
pub const PAGES: &[Page] = &[
    settings("sound", "Settings, Sound"),
    settings("display", "Settings, Display"),
    settings("network", "Settings, Network"),
    settings("wifi", "Settings, Wi-Fi"),
    settings("bluetooth", "Settings, Bluetooth & devices"),
    settings("printers", "Settings, Devices & printers"),
    settings("storage", "Settings, Storage"),
    settings("startup", "Settings, Startup apps"),
    settings("apps", "Settings, Apps"),
    settings("power", "Settings, Power"),
    settings("windows-update", "Settings, Windows Update"),
    settings("troubleshooting", "Settings, Troubleshooting"),
    settings("recovery", "Settings, Recovery"),
    settings("backup", "Settings, Backup"),
    settings("notifications", "Settings, Notifications"),
    settings("mouse", "Settings, Mouse & keyboard"),
    settings("accessibility", "Settings, Accessibility"),
    settings("personalization", "Settings, Personalization"),
    settings("privacy", "Settings, Privacy & security"),
    settings("virus-protection", "Settings, Virus protection"),
    settings("firewall", "Settings, Firewall"),
    settings("gaming", "Settings, Gaming & graphics"),
    settings("background", "Settings, Background"),
    settings("dock", "Settings, Dock"),
    settings("system", "Settings, System"),
    manage("devices", "Manage, Devices", "devices"),
    manage("events", "Manage, Events", "events"),
    manage("disks", "Manage, Disks", "disks"),
    manage("scheduled-tasks", "Manage, Scheduled tasks", "schedule"),
    Page {
        id: "tasks",
        name: "Tasks",
        program: "crowshell-tasks.exe",
        argument: "",
    },
];

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    Open(Page),
    Unmute,
    VolumeUp,
    RestartSound,
    RestartPrinting,
    ForgetAddresses,
    NewAddress,
    /// Keeps a program from starting at sign-in: its name in the list.
    StartupOff(String),
}

/// What the model calls the fixes, and when each helps.
pub const FIXES: &[(&str, &str)] = &[
    ("unmute", "turns the sound of the output device on"),
    ("volume_up", "sets the output device's volume to half"),
    (
        "restart_sound",
        "restarts Windows' sound service: when there is no sound though all looks right",
    ),
    (
        "restart_printing",
        "restarts Windows' print service: when nothing is printed",
    ),
    (
        "forget_addresses",
        "empties the DNS cache: when one website does not open",
    ),
    (
        "new_address",
        "asks the router for a new IP address: when there is no connection",
    ),
    (
        "startup_off",
        "keeps a program from starting at sign-in; target is its name from startup_programs",
    ),
];

impl Action {
    /// A fix by the name the model gives it. `programs`: the names of the programs that
    /// start by themselves (pure; unit tested).
    pub fn fix(name: &str, target: &str, programs: &[String]) -> Option<Self> {
        Some(match name {
            "unmute" => Action::Unmute,
            "volume_up" => Action::VolumeUp,
            "restart_sound" => Action::RestartSound,
            "restart_printing" => Action::RestartPrinting,
            "forget_addresses" => Action::ForgetAddresses,
            "new_address" => Action::NewAddress,
            "startup_off" => {
                let mut like = programs
                    .iter()
                    .filter(|p| p.eq_ignore_ascii_case(target.trim()));
                Action::StartupOff(like.next()?.clone())
            }
            _ => return None,
        })
    }

    /// A page by its name.
    pub fn open(page: &str) -> Option<Self> {
        let page = page.trim().to_ascii_lowercase();
        PAGES
            .iter()
            .find(|p| p.id == page)
            .map(|p| Action::Open(*p))
    }

    /// The line on its card.
    pub fn title(&self) -> String {
        match self {
            Action::Open(p) => format!("Open {}", p.name),
            Action::Unmute => "Turn the sound on".into(),
            Action::VolumeUp => "Set the volume to half".into(),
            Action::RestartSound => "Restart Windows' sound service".into(),
            Action::RestartPrinting => "Restart Windows' print service".into(),
            Action::ForgetAddresses => "Forget the addresses of websites".into(),
            Action::NewAddress => "Get a new network address".into(),
            Action::StartupOff(p) => format!("Don't start {p} at sign-in"),
        }
    }

    /// What exactly it does.
    pub fn what(&self) -> &'static str {
        match self {
            Action::Open(_) => "Only opens it. Nothing is changed",
            Action::Unmute => "Unmutes the device the sound plays on now",
            Action::VolumeUp => "Sets the device the sound plays on now to 50 %",
            Action::RestartSound => {
                "As administrator: stops and starts the services Audiosrv and \
                 AudioEndpointBuilder. What plays stops for a moment"
            }
            Action::RestartPrinting => {
                "As administrator: stops and starts the service Spooler. What is waiting to be \
                 printed stays"
            }
            Action::ForgetAddresses => "Runs ipconfig /flushdns. Websites are looked up anew",
            Action::NewAddress => "Runs ipconfig /renew. The network is gone for some seconds",
            Action::StartupOff(_) => {
                "Turns it off in Settings, Startup apps, where it can be turned on again"
            }
        }
    }

    /// What its button says.
    pub fn button(&self) -> &'static str {
        match self {
            Action::Open(_) => "Open",
            _ => "Run",
        }
    }

    /// Does it: only when the user clicked its button. Says what came of it. Blocks: worker
    /// threads only.
    pub fn run(&self) -> Result<String, String> {
        let words = |e: crow_win32::Error| match crow_win32::elevation::denied(&e) {
            true => "it needs an administrator: Settings, Troubleshooting can ask for one".into(),
            false => e.message(),
        };
        let quiet = |args: &str| {
            elevated::quietly(&elevated::system32("ipconfig.exe"), args)
                .and_then(elevated::error_of)
                .map_err(words)
        };
        match self {
            Action::Open(p) => open(p.program, p.argument).map(|()| "It is open".into()),
            Action::Unmute => {
                let d = speakers()?;
                sound::set_mute(&d.id, false).map_err(words)?;
                Ok(format!("{} is not muted any more", d.name))
            }
            Action::VolumeUp => {
                let d = speakers()?;
                sound::set_level(&d.id, 0.5).map_err(words)?;
                Ok(format!("{} is at 50 %", d.name))
            }
            Action::RestartSound => {
                // The other one stops and starts with it, or alone.
                let both = services::restart("AudioEndpointBuilder");
                if both.is_err() {
                    services::restart("Audiosrv").map_err(words)?;
                }
                services::start("Audiosrv").map_err(words)?;
                Ok("The sound service runs again".into())
            }
            Action::RestartPrinting => {
                services::restart("Spooler").map_err(words)?;
                Ok("The print service runs again".into())
            }
            Action::ForgetAddresses => quiet("/flushdns").map(|()| "They were forgotten".into()),
            Action::NewAddress => quiet("/renew").map(|()| "The address is new".into()),
            Action::StartupOff(name) => {
                let all = startup::list();
                let e = all
                    .iter()
                    .find(|e| e.name == *name && e.enabled)
                    .ok_or("it is not in the list any more")?;
                startup::set_enabled(e, false).map_err(words)?;
                Ok(format!("{name} does not start by itself any more"))
            }
        }
    }
}

fn speakers() -> Result<sound::Device, String> {
    let all = sound::devices().map_err(|e| e.message())?;
    all.into_iter()
        .find(|d| d.output && d.default)
        .ok_or_else(|| "there is nothing to play on".into())
}

/// Starts one of CrowShell's programs, next to this one.
pub fn open(program: &str, argument: &str) -> Result<(), String> {
    let path = std::env::current_exe()
        .ok()
        .map(|p| p.parent().unwrap_or(Path::new("")).join(program))
        .filter(|p| p.is_file())
        .ok_or_else(|| format!("{program} is not installed"))?;
    shell::run(&path.to_string_lossy(), argument).map_err(|e| e.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_the_list() {
        let programs = ["Discord".to_string()];
        for (name, _) in FIXES {
            let a = Action::fix(name, "discord", &programs).unwrap();
            assert!(!a.title().is_empty() && a.what().len() > 20, "{name}");
            assert_eq!(a.button(), "Run");
        }
        for bad in [
            "",
            "run",
            "cmd",
            "powershell",
            "format",
            "unmute; del",
            "Unmute",
            "delete_files",
        ] {
            assert_eq!(Action::fix(bad, "C:\\", &programs), None, "{bad}");
        }
        // Only programs that really start by themselves, under their own name.
        for bad in ["", "discord.exe", "Defender", "../x"] {
            assert_eq!(Action::fix("startup_off", bad, &programs), None, "{bad}");
        }
        let a = Action::fix("startup_off", " DISCORD ", &programs).unwrap();
        assert_eq!(a, Action::StartupOff("Discord".into()));
    }

    #[test]
    fn only_pages_of_ours() {
        assert_eq!(Action::open("Sound").unwrap().button(), "Open");
        for bad in ["", "cmd.exe", "http://x", "C:\\", "sound --x"] {
            assert_eq!(Action::open(bad), None, "{bad}");
        }
        for p in PAGES {
            assert!(p.program.starts_with("crowshell-"));
        }
        // What may run as an administrator says so.
        for a in [Action::RestartSound, Action::RestartPrinting] {
            assert!(a.what().contains("administrator"));
        }
    }
}
