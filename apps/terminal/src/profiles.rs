//! What can be run in a tab: the shells that are found, and what the user made of them in
//! Settings.

use std::path::PathBuf;

use crow_config::terminal::{Rgb, Terminal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub command: String,
    pub folder: Option<String>,
    pub glyph: char,
    pub scheme: String,
    pub font: String,
    pub size: Option<u8>,
    pub color: Option<Rgb>,
    pub admin: bool,
    pub hidden: bool,
}

const PROMPT: char = '\u{E756}';
const LINUX: char = '\u{E7C3}';
const CODE: char = '\u{E943}';

impl Profile {
    fn found(name: &str, command: String, glyph: char) -> Self {
        Self {
            name: name.into(),
            command,
            folder: None,
            glyph,
            scheme: String::new(),
            font: String::new(),
            size: None,
            color: None,
            admin: false,
            hidden: false,
        }
    }
}

/// PowerShell 7 (where installed), Windows PowerShell, Command Prompt, Git Bash (where Git
/// for Windows is installed) and each WSL distribution.
pub fn found() -> Vec<Profile> {
    let mut v = Vec::new();
    let pwsh = std::env::var_os("PATH")
        .and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("pwsh.exe"))
                .find(|f| f.is_file())
        })
        .or_else(|| {
            let f = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
            f.is_file().then_some(f)
        });
    if let Some(p) = pwsh {
        let command = format!("\"{}\" -NoLogo", p.display());
        v.push(Profile::found("PowerShell", command, CODE));
    }
    let command = "powershell.exe -NoLogo".into();
    v.push(Profile::found("Windows PowerShell", command, CODE));
    v.push(Profile::found("Command Prompt", "cmd.exe".into(), PROMPT));
    // Git for Windows: its bash, as a login shell (so its profile and prompt load).
    let git_bash = ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|base| {
            let base = PathBuf::from(base);
            [
                base.join(r"Git\bin\bash.exe"),
                base.join(r"Programs\Git\bin\bash.exe"),
            ]
        })
        .find(|p| p.is_file());
    if let Some(bash) = git_bash {
        let command = format!("\"{}\" --login -i", bash.display());
        v.push(Profile::found("Git Bash", command, LINUX));
    }
    for d in crow_win32::installed::wsl_distributions() {
        v.push(Profile::found(&d, format!("wsl.exe -d \"{d}\""), LINUX));
    }
    v
}

/// The ones that were found, as the user wants them, and the user's own after them.
pub fn all(found: Vec<Profile>, cfg: &Terminal) -> Vec<Profile> {
    let mut v = found;
    for u in &cfg.profiles {
        let i = match v.iter().position(|p| p.name == u.name) {
            Some(i) => i,
            None if !u.command.is_empty() => {
                v.push(Profile::found(&u.name, String::new(), PROMPT));
                v.len() - 1
            }
            // About one that is gone.
            None => continue,
        };
        let p = &mut v[i];
        if !u.command.is_empty() {
            p.command = expand(&u.command);
        }
        if !u.folder.is_empty() {
            p.folder = Some(expand(&u.folder));
        }
        p.glyph = u.glyph.unwrap_or(p.glyph);
        p.scheme = u.scheme.clone();
        p.font = u.font.clone();
        (p.size, p.color, p.admin) = (u.size, u.color, u.admin);
        p.hidden = u.hidden;
    }
    v
}

/// The profile a word of the command line or a setting means.
pub fn named(v: &[Profile], word: &str) -> Option<usize> {
    let name = match word.to_lowercase().as_str() {
        "pwsh" => "PowerShell",
        "powershell" => "Windows PowerShell",
        "cmd" => "Command Prompt",
        "bash" => "Git Bash",
        "wsl" => return v.iter().position(|p| p.command.starts_with("wsl.exe")),
        _ => word,
    };
    v.iter().position(|p| p.name.eq_ignore_ascii_case(name))
}

/// The profile that runs a program ("C:\Windows\System32\cmd.exe").
pub fn of_program(v: &[Profile], program: &str) -> Option<usize> {
    let name = |s: &str| {
        let file = s.rsplit(['\\', '/']).next().unwrap_or(s);
        file.trim_end_matches(".exe").to_lowercase()
    };
    let program = name(&program.to_lowercase());
    v.iter().position(|p| {
        let exe = program_of(&p.command);
        name(&exe.to_lowercase()) == program && (program != "wsl" && program != "bash")
    })
}

/// The program of a command line.
pub fn program_of(command: &str) -> &str {
    let c = command.trim_start();
    match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => c.split(' ').next().unwrap_or(c),
    }
}

/// "%USERPROFILE%\x" with what the variables stand for.
pub fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        let (before, after) = (&rest[..a], &rest[a + 1..]);
        out.push_str(before);
        let found = after.find('%').and_then(|b| {
            let v = std::env::var(&after[..b]).ok()?;
            Some((v, &after[b + 1..]))
        });
        match found {
            Some((v, after)) => {
                out.push_str(&v);
                rest = after;
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

/// PowerShell's prompt, with where it begins and the folder it is in told to the terminal.
/// The user's own prompt runs first: it may look at what the last command came to.
const PS_PROMPT: &str = "$global:__crow=$function:prompt; function global:prompt { \
    $p=&$global:__crow; $e=[char]27; \
    $l=$executionContext.SessionState.Path.CurrentLocation; $d=''; \
    if($l.Provider.Name -eq 'FileSystem') { $d=$e+']9;9;'+$l.ProviderPath+$e+'\\' } \
    $e+']133;A'+$e+'\\'+$d+$p }";

/// What Command Prompt shows as its prompt: the same, then the usual one.
const CMD_PROMPT: &str = "$e]133;A$e\\$e]9;9;$P$e\\$P$G";

/// A shell's command line, and what is added to its environment, so that it says where
/// commands begin and which folder it is in. Others stay as they are.
pub fn with_marks(command: &str) -> (String, Vec<(&'static str, String)>) {
    let program = program_of(command).to_lowercase();
    let name = program.rsplit(['\\', '/']).next().unwrap_or("");
    let lower = command.to_lowercase();
    match name.trim_end_matches(".exe") {
        "powershell" | "pwsh"
            if !["-command", "-file", "-c ", "-f ", "-enc", "/c"]
                .iter()
                .any(|a| lower.contains(a)) =>
        {
            let line = format!("{command} -NoExit -Command \"{PS_PROMPT}\"");
            (line, Vec::new())
        }
        "cmd" if std::env::var_os("PROMPT").is_none_or(|p| p == "$P$G") => {
            (command.into(), vec![("PROMPT", CMD_PROMPT.into())])
        }
        _ => (command.into(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crow_config::terminal as config;

    fn two() -> Vec<Profile> {
        vec![
            Profile::found("Windows PowerShell", "powershell.exe -NoLogo".into(), CODE),
            Profile::found("Command Prompt", "cmd.exe".into(), PROMPT),
        ]
    }

    #[test]
    fn the_user_changes_and_adds() {
        let mut cfg = Terminal::default();
        cfg.profile_mut("Command Prompt").color = Some((1, 2, 3));
        cfg.profiles.push(config::Profile {
            name: "Mine".into(),
            command: "x.exe".into(),
            ..Default::default()
        });
        cfg.profile_mut("Gone").hidden = true;
        let v = all(two(), &cfg);
        assert_eq!(v.len(), 3);
        assert_eq!(v[1].command, "cmd.exe");
        assert_eq!(v[1].color, Some((1, 2, 3)));
        assert_eq!(v[2].name, "Mine");
        assert_eq!(named(&v, "CMD"), Some(1));
        assert_eq!(named(&v, "mine"), Some(2));
        assert_eq!(named(&v, "nothing"), None);
        assert_eq!(of_program(&v, r"C:\Windows\System32\cmd.exe"), Some(1));
        assert_eq!(of_program(&v, r"C:\x\python.exe"), None);
    }

    #[test]
    fn programs_and_variables() {
        assert_eq!(program_of(r#""C:\a b\c.exe" -x"#), r"C:\a b\c.exe");
        assert_eq!(program_of("cmd.exe /k"), "cmd.exe");
        let windir = std::env::var("windir").unwrap();
        assert_eq!(
            expand(r"%windir%\x %nope% 5%"),
            format!(r"{windir}\x %nope% 5%")
        );
    }

    #[test]
    fn only_shells_get_marks() {
        let (line, _) = with_marks("powershell.exe -NoLogo");
        assert!(line.starts_with("powershell.exe -NoLogo -NoExit -Command \"$global"));
        // No quotation mark in it, nor a backslash before the last one.
        assert_eq!(line.matches('"').count(), 2);
        assert!(!line.contains("\\\""));
        for c in ["powershell.exe -File x.ps1", "wsl.exe -d x", "python"] {
            assert_eq!(with_marks(c), (c.to_string(), Vec::new()));
        }
    }
}
