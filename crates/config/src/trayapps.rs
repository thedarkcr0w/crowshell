//! The apps the dock has seen an icon of in the notification area, for Settings to choose from
//! which of them stand beside the clock: a line each in `%LOCALAPPDATA%\CrowShell\tray-apps`,
//! the program's file name in lower case (`discord.exe`) and the app's name.

use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("tray-apps"),
    )
}

fn parse(text: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = Vec::new();
    for (exe, name) in text.lines().filter_map(|l| l.split_once('\t')) {
        let (exe, name) = (key(exe), name.trim());
        if !exe.is_empty() && !all.iter().any(|(e, _)| *e == exe) {
            all.push((exe, name.to_string()));
        }
    }
    all
}

/// What an app is known by: the file name of its program, in lower case.
pub fn key(program: &str) -> String {
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    name.trim().to_lowercase()
}

pub fn load() -> Vec<(String, String)> {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// Adds an app the dock has not seen before.
pub fn add(program: &str, name: &str) -> std::io::Result<()> {
    let (exe, mut all) = (key(program), load());
    if exe.is_empty() || all.iter().any(|(e, _)| *e == exe) {
        return Ok(());
    }
    all.push((exe, name.replace(['\t', '\r', '\n'], " ")));
    let text: String = all.iter().map(|(e, n)| format!("{e}\t{n}\n")).collect();
    let p = path().ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(p, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_known_by_their_program() {
        assert_eq!(key(r"C:\Program Files\Discord\Discord.exe"), "discord.exe");
        let all = parse("Discord.exe\tDiscord\nnonsense\ndiscord.exe\tAgain\nsteam.exe\tSteam\n");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], ("discord.exe".into(), "Discord".into()));
    }
}
