//! What the user chose: `%LOCALAPPDATA%\CrowShell\agent\agent.ini`, in the style of
//! `crow-config` (key = value, unknown lines kept, bad values fall back, written whole).
//!
//! ```text
//! on = true
//! model = qwen3.8-27b
//! idle = 5
//! games = true
//! server = Media PC | http://192.168.0.20:11434 | qwen3.5:9b | key
//! where = http://192.168.0.20:11434
//! ```
//!
//! Keys for servers are not in here but in Windows' Credential Manager.

use std::path::{Path, PathBuf};

use crow_win32::credentials;

/// A server on another PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    /// The user's name for it.
    pub name: String,
    /// "http://host:port", which it is known by.
    pub address: String,
    /// The model to ask there.
    pub model: String,
    /// It wants a key, which [`Server::secret`] knows.
    pub key: bool,
    /// The user said yes to it although it is not on this network.
    pub far: bool,
}

impl Server {
    fn parse(v: &str) -> Option<Self> {
        let mut parts = v.split('|').map(str::trim);
        let s = Self {
            name: parts.next()?.to_string(),
            address: parts.next()?.to_string(),
            model: parts.next().unwrap_or_default().to_string(),
            ..Default::default()
        };
        let mut s = match s.address.is_empty() {
            true => return None,
            false => s,
        };
        for word in parts.flat_map(str::split_whitespace) {
            match word {
                "key" => s.key = true,
                "far" => s.far = true,
                _ => {}
            }
        }
        Some(s)
    }

    fn to_text(&self) -> String {
        let clean = |t: &str| t.replace(['|', '\r', '\n'], " ").trim().to_string();
        let mut marks = Vec::new();
        if self.key {
            marks.push("key");
        }
        if self.far {
            marks.push("far");
        }
        let (name, model) = (clean(&self.name), clean(&self.model));
        format!("{name} | {} | {model} | {}", self.address, marks.join(" "))
    }

    fn secret_name(&self) -> String {
        format!("PC helper at {}", self.address)
    }

    /// Its key.
    pub fn secret(&self) -> Option<String> {
        self.key
            .then(|| credentials::own(&self.secret_name()))
            .flatten()
    }

    /// Keeps its key, or forgets it.
    pub fn set_secret(&mut self, key: Option<&str>) -> crow_win32::Result<()> {
        credentials::set_own(&self.secret_name(), key)?;
        self.key = key.is_some();
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub on: bool,
    /// The model on this PC to ask (its id in the catalog); empty: none yet.
    pub model: String,
    /// Minutes after which it lets go of the memory; 0: when its window closes.
    pub idle: u32,
    /// It lets go of the memory while something fills the screen.
    pub games: bool,
    /// It takes its time.
    pub think: bool,
    /// It may look things up on this PC.
    pub look: bool,
    /// It may suggest things to do.
    pub fixes: bool,
    /// Where models are put; `None`: the usual place.
    pub folder: Option<PathBuf>,
    /// Where they were put before.
    pub folders: Vec<PathBuf>,
    pub servers: Vec<Server>,
    /// The address of the server to ask instead of this PC.
    pub at: Option<String>,
    /// The user knows that questions go to another PC then.
    pub told: bool,
    /// Lines that are not known.
    pub extra: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            on: false,
            model: String::new(),
            idle: 5,
            games: true,
            think: false,
            look: true,
            fixes: true,
            folder: None,
            folders: Vec::new(),
            servers: Vec::new(),
            at: None,
            told: false,
            extra: Vec::new(),
        }
    }
}

/// Where the helper keeps everything (but models, perhaps). `CROWSHELL_AGENT_DIR` puts it
/// elsewhere (checks).
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CROWSHELL_AGENT_DIR") {
        return d.into();
    }
    let local = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    local.join("CrowShell").join("agent")
}

/// Writes a file whole, so that a crash never leaves half of one.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            let Some((k, v)) = l.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else {
                c.extra.push(l.into());
                continue;
            };
            let yes = |or: bool| match v {
                "true" | "on" | "yes" | "1" => true,
                "false" | "off" | "no" | "0" => false,
                _ => or,
            };
            match k {
                "on" => c.on = yes(false),
                "model" => c.model = v.into(),
                "idle" => c.idle = v.parse().unwrap_or(5),
                "games" => c.games = yes(true),
                "think" => c.think = yes(false),
                "look" => c.look = yes(true),
                "fixes" => c.fixes = yes(true),
                "told" => c.told = yes(false),
                "folder" => c.folder = (!v.is_empty()).then(|| v.into()),
                "folder.before" => c.folders.push(v.into()),
                "where" => c.at = (!v.is_empty()).then(|| v.into()),
                "server" => c.servers.extend(Server::parse(v)),
                _ => c.extra.push(l.into()),
            }
        }
        // A server that was removed is not asked.
        let known = |a: &String| c.servers.iter().any(|s| s.address == *a);
        c.at = c.at.take().filter(known);
        c
    }

    pub fn to_text(&self) -> String {
        let mut out = format!(
            "on = {}\nmodel = {}\nidle = {}\ngames = {}\nthink = {}\nlook = {}\nfixes = {}\ntold = {}\n",
            self.on,
            self.model,
            self.idle,
            self.games,
            self.think,
            self.look,
            self.fixes,
            self.told
        );
        let mut line = |k: &str, v: &str| out.push_str(&format!("{k} = {v}\n"));
        if let Some(f) = &self.folder {
            line("folder", &f.display().to_string());
        }
        for f in &self.folders {
            line("folder.before", &f.display().to_string());
        }
        for s in &self.servers {
            line("server", &s.to_text());
        }
        if let Some(a) = &self.at {
            line("where", a);
        }
        for l in &self.extra {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    fn path() -> PathBuf {
        dir().join("agent.ini")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        write(&Self::path(), &self.to_text())
    }

    /// The server to ask, when it is not this PC.
    pub fn server(&self) -> Option<&Server> {
        let at = self.at.as_ref()?;
        self.servers.iter().find(|s| s.address == *at)
    }

    /// The usual place for models.
    pub fn usual_folder() -> PathBuf {
        dir().join("models")
    }

    /// Where new models are put.
    pub fn folder(&self) -> PathBuf {
        self.folder.clone().unwrap_or_else(Self::usual_folder)
    }

    /// Puts models elsewhere from now on; those that are there already stay where they are.
    pub fn set_folder(&mut self, to: Option<PathBuf>) {
        let old = self.folder();
        self.folder = to.filter(|t| *t != Self::usual_folder());
        let new = self.folder();
        if !self.folders.contains(&old) {
            self.folders.push(old);
        }
        self.folders
            .retain(|f| *f != new && *f != Self::usual_folder());
    }

    /// Everywhere models may be.
    pub fn all_folders(&self) -> Vec<PathBuf> {
        let mut v = vec![self.folder()];
        for f in self.folders.iter().cloned().chain([Self::usual_folder()]) {
            if !v.contains(&f) {
                v.push(f);
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut c = Config {
            on: true,
            model: "qwen".into(),
            idle: 0,
            ..Config::default()
        };
        c.servers.push(Server {
            name: "Media | PC".into(),
            address: "http://192.168.0.20:11434".into(),
            model: "qwen3.5:9b".into(),
            key: true,
            far: false,
        });
        c.at = Some("http://192.168.0.20:11434".into());
        let text = c.to_text() + "later = 1\n";
        let d = Config::parse(&text);
        assert_eq!(d.servers[0].name, "Media   PC");
        assert!(d.servers[0].key && !d.servers[0].far);
        assert_eq!(d.server().unwrap().model, "qwen3.5:9b");
        assert_eq!((d.on, d.idle, d.games), (true, 0, true));
        assert_eq!(d.to_text(), text);
    }

    #[test]
    fn bad_values_fall_back() {
        let c = Config::parse("on=maybe\nidle=x\nserver = |\nwhere = http://gone\njunk");
        assert_eq!(
            c,
            Config {
                extra: vec!["junk".into()],
                ..Config::default()
            }
        );
    }

    #[test]
    fn folders_are_remembered() {
        let mut c = Config::default();
        c.set_folder(Some("D:\\Models".into()));
        c.set_folder(Some("E:\\Models".into()));
        assert_eq!(c.folder(), PathBuf::from("E:\\Models"));
        assert_eq!(c.all_folders().len(), 3);
        c.set_folder(None);
        assert_eq!(c.folder, None);
        assert_eq!(c.all_folders().len(), 3);
    }
}
