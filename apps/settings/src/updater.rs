//! Updating CrowShell from its GitHub releases (Settings > About, and the dock's daily check).
//!
//! - Checking: GitHub's REST API, `GET /repos/thedarkcr0w/crowshell/releases/latest` (or
//!   `/releases`, when pre-releases count too), through Windows' own HTTPS client
//!   (`crow_win32::http`) as "CrowShell-Updater"; nothing of the user's is sent. What is not
//!   there (404: no release yet, or the repository is private), the limit of questions an hour
//!   (403 or 429, and when to try again), no network and a release without our package are
//!   each said as they are ([`Problem`]).
//!   <https://docs.github.com/en/rest/releases/releases#get-the-latest-release>
//!   <https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api>
//! - The package is the release's `CrowShell-<version>.zip`, made by
//!   `scripts/make-release.ps1`. It is downloaded to `%LOCALAPPDATA%\CrowShell\updates` on a
//!   worker and counts only when its SHA-256 is the one GitHub gives for the asset (its
//!   `digest`) or, without that, the one in the release's `CrowShell-<version>.zip.sha256`.
//!   Without either it is not installed.
//! - Unpacking: `crow_agent::zip`, which looks at every name in the ZIP first (nothing may
//!   leave the folder, no links) and then has Windows' `tar.exe` unpack it, as the PC helper
//!   does with what it downloads (Files' own ZIP reader belongs to Files).
//! - Installing: the package's own `install.ps1 -From <package>\bin`, without `-Settings` (the
//!   user's settings stay) and without `-TaskManager` (install.ps1 keeps Tasks' copy current by
//!   itself where it has Task Manager's place). It closes the dock, puts the new programs in
//!   place and starts the dock again; it is run by this program with `--install-update`,
//!   started through WMI (`Win32_Process.Create`, as install.ps1 starts the dock) so that it
//!   outlives Settings and the dock, with what it says written to a log beside the download.
//!   An older or equal version is installed only when the user clicks "Install anyway".

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crow_agent::download::{self, Failure, Item, Step};
use crow_agent::json::Json;
use crow_config::CROWSHELL_VERSION;
use crow_config::update::{self, Version};
use crow_win32::{elevated, fileinfo, http};

/// Who asks: the program's name, nothing of the user's.
pub const AGENT: &str = "CrowShell-Updater";
const API: &str = "https://api.github.com/repos/thedarkcr0w/crowshell";
/// The releases' page.
pub const RELEASES: &str = "https://github.com/thedarkcr0w/crowshell/releases";
/// What the dock starts once a day, when the user wants that.
pub const CHECK_FLAG: &str = "--check-updates";
/// What runs the package's install.ps1, started through WMI.
pub const INSTALL_FLAG: &str = "--install-update";
/// The most of an answer that is read.
const MOST: usize = 8 << 20;
/// The most of the notes that is shown.
const MOST_NOTES: usize = 4000;
/// Where install.ps1 puts CrowShell.
pub const INSTALL_DIR: &str = r"%LOCALAPPDATA%\Programs\CrowShell";

/// The version that runs.
pub fn installed() -> Version {
    Version::parse(CROWSHELL_VERSION).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
        pre: Vec::new(),
    })
}

/// A file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// Where it is downloaded from.
    pub url: String,
    pub size: u64,
    /// Its SHA-256 as GitHub worked it out, in lowercase hexadecimal.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub title: String,
    /// When it was published: year, month, day.
    pub date: Option<(u16, u16, u16)>,
    /// What is new, as plain text.
    pub notes: String,
    /// Its page on GitHub.
    pub page: String,
    pub prerelease: bool,
    /// `CrowShell-<version>.zip`.
    pub package: Option<Asset>,
    /// `CrowShell-<version>.zip.sha256`.
    pub checksums: Option<Asset>,
}

impl Release {
    /// What it can be checked with: GitHub's digest or the `.sha256` file.
    pub fn checkable(&self) -> bool {
        let p = self.package.as_ref();
        p.is_some_and(|p| p.digest.is_some()) || self.checksums.is_some()
    }

    /// It can be downloaded and checked.
    pub fn installable(&self) -> bool {
        self.package.is_some() && self.checkable()
    }
}

/// What GitHub answered.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub limit_left: Option<u64>,
    pub limit_reset: Option<u64>,
    pub retry_after: Option<u64>,
}

/// How GitHub is asked; made up in the tests.
pub trait Transport {
    /// `api`: a question of GitHub's REST API, else a file. `Err` says why there was no answer.
    fn get(&self, url: &str, api: bool) -> Result<Answer, String>;
}

/// GitHub itself, through Windows' HTTPS client. Blocks: worker threads only.
pub struct GitHub;

impl Transport for GitHub {
    fn get(&self, url: &str, api: bool) -> Result<Answer, String> {
        let url = http::Url::parse(url).ok_or("its address is wrong")?;
        let headers: Vec<String> = match api {
            true => vec![
                "Accept: application/vnd.github+json".into(),
                "X-GitHub-Api-Version: 2022-11-28".into(),
            ],
            false => vec!["Accept: application/octet-stream".into()],
        };
        let r = http::Request {
            method: "GET",
            url: &url,
            headers: &headers,
            body: &[],
            patience: Duration::from_secs(30),
        };
        let mut a = Answer::default();
        let mut too_big = false;
        let done = http::request_as(AGENT, &r, |h, data| {
            if data.is_empty() {
                a.status = h.status;
                (a.limit_left, a.limit_reset, a.retry_after) =
                    (h.limit_left, h.limit_reset, h.retry_after);
                return true;
            }
            too_big = a.body.len() + data.len() > MOST;
            a.body.extend_from_slice(data);
            !too_big
        });
        match done {
            Ok(()) => Ok(a),
            Err(_) if too_big => Ok(a), // `check` finds it can't be read
            Err(e) => Err(http::words(&e)),
        }
    }
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// 404: no release yet, or the repository is private.
    NoReleases,
    /// Too many questions; when GitHub answers again, seconds since 1970.
    Limited(Option<u64>),
    /// GitHub could not be reached, and why.
    Offline(String),
    /// Another answer.
    Refused(u16),
    /// An answer that is no release.
    Unreadable,
}

impl Problem {
    /// In words for the page (`now`, seconds since 1970).
    pub fn words(&self, now: u64) -> String {
        match self {
            Problem::NoReleases => "GitHub has no release of CrowShell yet, or the repository \
                                    is private (then GitHub shows its releases to nobody who \
                                    isn't signed in)"
                .into(),
            Problem::Limited(when) => {
                let when = when.map_or("in an hour".into(), |t| until(t, now));
                format!(
                    "GitHub answers only so many questions an hour from one address. Try again \
                     {when}"
                )
            }
            Problem::Offline(why) => format!("GitHub can't be reached: {why}"),
            Problem::Refused(code) => format!("GitHub said no ({code})"),
            Problem::Unreadable => "GitHub's answer can't be read".into(),
        }
    }
}

/// "after 14:32 (in 12 minutes)".
fn until(t: u64, now: u64) -> String {
    let minutes = t.saturating_sub(now).div_ceil(60).max(1);
    let at = crow_win32::clock::from_unix(t).map(|l| {
        let time = String::from_utf16_lossy(&l.time_short());
        match minutes {
            m if m < 18 * 60 => time,
            _ => format!("{} {time}", String::from_utf16_lossy(&l.date_short())),
        }
    });
    let s = if minutes == 1 { "" } else { "s" };
    match at {
        Some(at) => format!("after {at} (in {minutes} minute{s})"),
        None => format!("in {minutes} minute{s}"),
    }
}

/// Asks GitHub for the newest release (`now`: seconds since 1970). `None`: there is none to
/// update from (pre-releases only, while they don't count).
pub fn check(t: &impl Transport, prereleases: bool, now: u64) -> Result<Option<Release>, Problem> {
    let url = match prereleases {
        true => format!("{API}/releases?per_page=30"),
        false => format!("{API}/releases/latest"),
    };
    let a = t.get(&url, true).map_err(Problem::Offline)?;
    match a.status {
        200 => {}
        404 => return Err(Problem::NoReleases),
        403 | 429 if a.status == 429 || a.limit_left == Some(0) || a.retry_after.is_some() => {
            let when = a.limit_reset.or(a.retry_after.map(|s| now + s));
            return Err(Problem::Limited(when));
        }
        s => return Err(Problem::Refused(s)),
    }
    let text = std::str::from_utf8(&a.body).map_err(|_| Problem::Unreadable)?;
    let json = Json::parse(text).ok_or(Problem::Unreadable)?;
    match prereleases {
        true if !matches!(json, Json::List(_)) => Err(Problem::Unreadable),
        true => Ok(json
            .list()
            .iter()
            .filter_map(release)
            .max_by(|a, b| a.version.cmp(&b.version))),
        // The latest is never a draft or a pre-release.
        false => match release(&json) {
            Some(r) if !r.prerelease => Ok(Some(r)),
            Some(_) => Ok(None),
            None => Err(Problem::Unreadable),
        },
    }
}

/// A release as GitHub describes it (pure; unit tested); none for a draft or a tag that is no
/// version.
fn release(j: &Json) -> Option<Release> {
    if j.get("draft") == Some(&Json::Bool(true)) {
        return None;
    }
    let tag = j.field("tag_name")?.to_string();
    let version = Version::parse(&tag)?;
    let assets: Vec<Asset> = assets_of(j);
    let wanted = format!("CrowShell-{version}.zip");
    let ours = |a: &&Asset| {
        let n = a.name.to_ascii_lowercase();
        n.starts_with("crowshell-") && n.ends_with(".zip")
    };
    let package = assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&wanted))
        .or_else(
            || match assets.iter().filter(ours).collect::<Vec<_>>()[..] {
                [only] => Some(only),
                _ => None,
            },
        )
        .cloned();
    let checksums = package.as_ref().and_then(|p| {
        let name = format!("{}.sha256", p.name);
        assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&name))
            .cloned()
    });
    Some(Release {
        title: j
            .field("name")
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(tag.as_str())
            .to_string(),
        tag,
        version,
        date: j.field("published_at").and_then(day),
        notes: plain(j.field("body").unwrap_or_default()),
        page: j.field("html_url").unwrap_or(RELEASES).to_string(),
        prerelease: j.get("prerelease") == Some(&Json::Bool(true)),
        package,
        checksums,
    })
}

fn assets_of(j: &Json) -> Vec<Asset> {
    let all = j.get("assets").map_or(&[][..], Json::list);
    all.iter()
        .filter_map(|a| {
            let size = a.get("size")?.number().filter(|n| *n >= 0.0)? as u64;
            Some(Asset {
                name: a.field("name")?.to_string(),
                url: a.field("browser_download_url")?.to_string(),
                size,
                digest: a.field("digest").and_then(digest),
            })
        })
        .collect()
}

/// "2026-12-15T10:00:00Z": the day.
fn day(s: &str) -> Option<(u16, u16, u16)> {
    let mut parts = s.get(..10)?.split('-').map(|p| p.parse::<u16>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

fn sha256_hex(s: &str) -> Option<String> {
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// GitHub's "sha256:abc…" (pure; unit tested). Other kinds are not taken.
pub fn digest(s: &str) -> Option<String> {
    sha256_hex(s.trim().strip_prefix("sha256:")?)
}

/// The SHA-256 a `.sha256` file gives for `name`: "hex  name", "hex *name" or only the hex
/// (pure; unit tested).
pub fn sum_in(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let hex = sha256_hex(words.next()?)?;
        match words.next().map(|n| n.trim_start_matches('*')) {
            None => Some(hex),
            Some(n) if n.eq_ignore_ascii_case(name) => Some(hex),
            Some(_) => None,
        }
    })
}

/// What the download must be (pure; unit tested): GitHub's digest, or the `.sha256` file's;
/// when both are there they must agree.
pub fn expected(digest: Option<&str>, file: Option<&str>) -> Result<String, String> {
    match (digest, file) {
        (Some(d), Some(f)) if !d.eq_ignore_ascii_case(f) => Err(
            "GitHub's SHA-256 of the package and the release's .sha256 file disagree, so it \
             isn't installed"
                .into(),
        ),
        (Some(s), _) | (None, Some(s)) => Ok(s.to_ascii_lowercase()),
        (None, None) => Err(
            "The release has no SHA-256 to check the download with, so it isn't installed".into(),
        ),
    }
}

/// Markdown as plain text (pure; unit tested): headings and emphasis without their marks,
/// lists with bullets, links as their words, no pictures or comments; at most [`MOST_NOTES`].
pub fn plain(md: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut fenced, mut comment) = (false, false);
    for line in md.lines() {
        let mut line = line.trim_end().to_string();
        let said = !line.trim().is_empty();
        // <!-- … -->, also over lines.
        loop {
            if comment {
                match line.find("-->") {
                    Some(i) => (line, comment) = (line[i + 3..].to_string(), false),
                    None => {
                        line.clear();
                        break;
                    }
                }
            }
            match line.find("<!--") {
                Some(i) => {
                    let rest = line[i + 4..].to_string();
                    line.truncate(i);
                    match rest.find("-->") {
                        Some(j) => line.push_str(&rest[j + 3..]),
                        None => {
                            comment = true;
                            break;
                        }
                    }
                }
                None => break,
            }
        }
        // A line of a comment only is no empty line.
        if said && line.trim().is_empty() && !fenced {
            continue;
        }
        let s = line.trim_start();
        if s.starts_with("```") || s.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            out.push(format!("    {line}"));
            continue;
        }
        let indent = (line.len() - s.len()) / 2;
        let bare: Vec<char> = s.chars().filter(|c| *c != ' ').collect();
        if bare.len() >= 3 && ['-', '*', '_'].iter().any(|m| bare.iter().all(|c| c == m)) {
            out.push(String::new());
            continue;
        }
        let s = s.trim_start_matches('>').trim_start();
        let text = if let Some(h) = s.strip_prefix('#') {
            let h = h.trim_start_matches('#');
            match h.starts_with(' ') || h.is_empty() {
                true => h.trim().trim_end_matches('#').trim_end().to_string(),
                false => s.to_string(),
            }
        } else if let Some(item) = ["- ", "* ", "+ "].iter().find_map(|b| s.strip_prefix(b)) {
            let item = item
                .strip_prefix("[ ] ")
                .or(item.strip_prefix("[x] "))
                .unwrap_or(item);
            format!("{}\u{2022} {item}", "  ".repeat(indent))
        } else {
            s.to_string()
        };
        out.push(inline(&text));
    }
    // One empty line between paragraphs at most.
    let mut text = String::new();
    let mut blank = true;
    for l in out {
        let empty = l.trim().is_empty();
        if empty && blank {
            continue;
        }
        blank = empty;
        text.push_str(l.trim_end());
        text.push('\n');
    }
    let text = text.trim_end();
    match text.char_indices().nth(MOST_NOTES) {
        Some((cut, _)) => {
            let cut = text[..cut].rfind('\n').unwrap_or(cut);
            format!("{}\n\u{2026}", text[..cut].trim_end())
        }
        None => text.to_string(),
    }
}

/// Links, pictures, code and emphasis in a line.
fn inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['[', '!']) {
        let picture = rest[i..].starts_with("![");
        let open = i + usize::from(picture);
        if rest.as_bytes().get(open) != Some(&b'[') {
            out.push_str(&rest[..=i]);
            rest = &rest[i + 1..];
            continue;
        }
        // [words](address), whose address may have brackets of its own.
        let link = rest[open..].find("](").and_then(|close| {
            let close = open + close;
            let mut depth = 0;
            let end = rest[close + 1..].char_indices().find_map(|(j, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                (depth == 0).then_some(close + 1 + j)
            })?;
            Some((close, end))
        });
        match link {
            Some((close, end)) => {
                out.push_str(&rest[..i]);
                if !picture {
                    out.push_str(&rest[open + 1..close]);
                }
                rest = &rest[end + 1..];
            }
            None => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    let mut out = out
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");
    for (tag, by) in [
        ("<br>", " "),
        ("<br/>", " "),
        ("<br />", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(tag, by);
    }
    out
}

// --- Downloading and installing ---------------------------------------------------------------

/// What the work says, as it goes.
#[derive(Debug, PartialEq)]
pub enum Said {
    Checked(Box<Result<Option<Release>, Problem>>),
    /// Bytes there, of how many, at how many a second.
    Getting(u64, u64, f64),
    /// The download's SHA-256 is worked out.
    Verifying,
    Unpacking,
    /// install.ps1 runs; what it says goes to this log.
    Installing(PathBuf),
    Failed(String),
    /// The user stopped it.
    Stopped,
}

/// Of the names in the updates folder, those of other versions (pure; unit tested): earlier
/// downloads, what was unpacked of them and their logs. What the daily check found stays.
pub fn stale(names: &[String], keep: &Version) -> Vec<String> {
    let zip = format!("crowshell-{keep}.zip").to_ascii_lowercase();
    let part = format!("{zip}.part");
    names
        .iter()
        .filter(|n| {
            let n = n.to_ascii_lowercase();
            (n.starts_with("crowshell-") || n.starts_with("install-")) && n != zip && n != part
        })
        .cloned()
        .collect()
}

fn clean(dir: &Path, keep: &Version) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let names: Vec<String> = read
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for n in stale(&names, keep) {
        let p = dir.join(&n);
        let _ = match p.is_dir() {
            true => std::fs::remove_dir_all(&p),
            false => std::fs::remove_file(&p),
        };
    }
}

/// What is run to install a package that was unpacked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The package's folder: install.ps1, bin\.
    pub root: PathBuf,
    pub log: PathBuf,
}

impl Plan {
    /// The package in what was unpacked to `dir`: there, or in the one folder in it (pure but
    /// for reading the folder; unit tested).
    pub fn of(dir: &Path, log: &Path) -> Result<Self, String> {
        let whole = |d: &Path| {
            d.join("install.ps1").is_file() && d.join("bin").join("crowshell.exe").is_file()
        };
        let mut found: Vec<PathBuf> = Vec::new();
        if whole(dir) {
            found.push(dir.to_path_buf());
        }
        if let Ok(read) = std::fs::read_dir(dir) {
            found.extend(
                read.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir() && whole(p)),
            );
        }
        match &found[..] {
            [root] => Ok(Self {
                root: root.clone(),
                log: log.to_path_buf(),
            }),
            [] => Err("The package has no install.ps1 and bin\\crowshell.exe in it".into()),
            _ => Err("The package has more than one CrowShell in it".into()),
        }
    }

    /// The version the package says it is (its `version.txt`), when it says one.
    pub fn version(&self) -> Option<Version> {
        let text = std::fs::read_to_string(self.root.join("version.txt")).ok()?;
        Version::parse(&text)
    }

    pub fn powershell() -> String {
        elevated::system32(r"WindowsPowerShell\v1.0\powershell.exe")
    }

    /// install.ps1's arguments: the package's programs, and nothing else. Never `-Settings`
    /// (the user's settings stay as they are) and never `-TaskManager` (install.ps1 keeps the
    /// copy of Tasks current where it has Task Manager's place).
    pub fn arguments(&self) -> String {
        let script = self.root.join("install.ps1");
        let bin = self.root.join("bin");
        format!(
            "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File {} -From {}",
            elevated::quoted(&script.to_string_lossy()),
            elevated::quoted(&bin.to_string_lossy()),
        )
    }

    /// This program's command line that runs it ([`install_command`]).
    pub fn command_line(&self, this: &str) -> String {
        format!(
            "{} {INSTALL_FLAG} {} {}",
            elevated::quoted(this),
            elevated::quoted(&self.root.to_string_lossy()),
            elevated::quoted(&self.log.to_string_lossy()),
        )
    }
}

/// How fast it goes: bytes a second over the last few seconds.
struct Pace {
    at: Instant,
    bytes: u64,
    speed: f64,
}

impl Pace {
    fn new(bytes: u64) -> Self {
        Self {
            at: Instant::now(),
            bytes,
            speed: 0.0,
        }
    }

    /// The bytes there now; whether it is time to say so.
    fn now(&mut self, bytes: u64) -> bool {
        let gone = self.at.elapsed().as_secs_f64();
        if gone < 0.4 {
            return false;
        }
        let now = bytes.saturating_sub(self.bytes) as f64 / gone;
        self.speed = match self.speed {
            0.0 => now,
            s => s * 0.6 + now * 0.4,
        };
        (self.at, self.bytes) = (Instant::now(), bytes);
        true
    }
}

/// Downloads the release's package, checks it, unpacks it and starts install.ps1 (worker
/// threads only). An older or equal version only when `anyway`.
pub fn get_and_install(
    t: &impl Transport,
    r: &Release,
    anyway: bool,
    stop: &AtomicBool,
    tell: &dyn Fn(Said),
) {
    match fetch(t, r, anyway, stop, tell).and_then(|dir| start(r, &dir)) {
        Ok(log) => tell(Said::Installing(log)),
        Err(None) => tell(Said::Stopped),
        Err(Some(why)) => tell(Said::Failed(why)),
    }
}

/// Up to an unpacked package: the folder it is in. `Err(None)`: stopped.
fn fetch(
    t: &impl Transport,
    r: &Release,
    anyway: bool,
    stop: &AtomicBool,
    tell: &dyn Fn(Said),
) -> Result<PathBuf, Option<String>> {
    let said = |s: &str| Some(s.to_string());
    if r.version <= installed() && !anyway {
        return Err(said("This version is not newer than the one installed"));
    }
    let package = r
        .package
        .as_ref()
        .ok_or(said("The release has no package for Windows"))?;
    let dir = update::folder().ok_or(said("There is no folder for it (LOCALAPPDATA)"))?;
    std::fs::create_dir_all(&dir).map_err(|e| Some(format!("It can't be saved: {e}")))?;
    clean(&dir, &r.version);
    // What it is to be.
    let file = match &r.checksums {
        Some(c) if package.digest.is_none() => {
            let a = t
                .get(&c.url, false)
                .map_err(|e| Some(format!("The .sha256 file can't be read: {e}")))?;
            match a.status {
                200 => sum_in(&String::from_utf8_lossy(&a.body), &package.name),
                s => {
                    return Err(Some(format!(
                        "The .sha256 file can't be read: GitHub says {s}"
                    )));
                }
            }
        }
        _ => None,
    };
    let sha = expected(package.digest.as_deref(), file.as_deref()).map_err(Some)?;
    let zip = dir.join(format!("CrowShell-{}.zip", r.version));
    let item = Item {
        url: package.url.clone(),
        to: zip.clone(),
        size: package.size,
        sha256: sha.clone(),
    };
    let mut pace = Pace::new(download::have(&item));
    let mut verifying = false;
    let got = download::fetch_as(AGENT, &item, Duration::from_secs(2), |step, n| {
        match step {
            Step::Downloading if pace.now(n) => tell(Said::Getting(n, package.size, pace.speed)),
            Step::Checking if !std::mem::replace(&mut verifying, true) => tell(Said::Verifying),
            _ => {}
        }
        !stop.load(Ordering::Relaxed)
    });
    match got {
        Ok(()) => {}
        Err(Failure::Stopped) => return Err(None),
        Err(Failure::Said(why)) => return Err(Some(why)),
    }
    // Once more, also of one that was there already.
    tell(Said::Verifying);
    let found = fileinfo::sha256(&zip, |_| !stop.load(Ordering::Relaxed))
        .map_err(|e| Some(format!("It can't be read: {}", e.message())))?
        .ok_or(None)?;
    if !found.eq_ignore_ascii_case(&sha) {
        let _ = std::fs::remove_file(&zip);
        return Err(said(
            "The download is not what GitHub says it is, and was thrown away",
        ));
    }
    tell(Said::Unpacking);
    let into = dir.join(format!("CrowShell-{}", r.version));
    let _ = std::fs::remove_dir_all(&into);
    std::fs::create_dir_all(&into).map_err(|e| Some(format!("It can't be unpacked: {e}")))?;
    crow_agent::zip::unpack(&zip, &into).map_err(Some)?;
    Ok(into)
}

/// Starts install.ps1 for what was unpacked to `dir`: the log.
fn start(r: &Release, dir: &Path) -> Result<PathBuf, Option<String>> {
    let log = dir.with_file_name(format!("install-{}.log", r.version));
    let plan = Plan::of(dir, &log).map_err(Some)?;
    if let Some(v) = plan.version().filter(|v| *v != r.version) {
        return Err(Some(format!(
            "The package says it is {v}, not {}",
            r.version
        )));
    }
    let this =
        std::env::current_exe().map_err(|e| Some(format!("Settings can't find itself: {e}")))?;
    let line = plan.command_line(&this.to_string_lossy());
    let folder = plan.root.to_string_lossy().into_owned();
    detached(&line, &folder).map_err(Some)?;
    Ok(log)
}

/// Starts a command line through WMI, as install.ps1 starts the dock: not a child of this
/// process, so it is not ended with it (or with the job it may be in).
/// <https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/create-method-in-class-win32-process>
fn detached(line: &str, folder: &str) -> Result<(), String> {
    use crow_win32::hw::wmi::Wmi;
    use crow_win32::wmido::Arg;
    let args = [
        ("CommandLine", Arg::Text(line)),
        ("CurrentDirectory", Arg::Text(folder)),
    ];
    let r =
        Wmi::connect(r"root\cimv2").and_then(|w| w.run_method("Win32_Process", "Create", &args));
    match r {
        Ok(Some(0)) => Ok(()),
        Ok(code) => Err(format!(
            "Windows didn't start the installer ({})",
            code.unwrap_or(1)
        )),
        Err(e) => Err(format!(
            "Windows didn't start the installer: {}",
            e.message()
        )),
    }
}

/// `--install-update <package> <log>`: runs the package's install.ps1 without a window, what
/// it says into the log; its exit code.
pub fn install_command(root: &str, log: &str) -> u32 {
    let plan = Plan {
        root: PathBuf::from(root),
        log: PathBuf::from(log),
    };
    let Ok(mut file) = std::fs::File::create(&plan.log) else {
        return 5;
    };
    let (program, args) = (Plan::powershell(), plan.arguments());
    let to = plan.version().map_or("?".into(), |v| v.to_string());
    let _ = writeln!(
        file,
        "CrowShell {} to {to}\r\n{program} {args}\r\n",
        installed()
    );
    let (Ok(out), Ok(err)) = (file.try_clone(), file.try_clone()) else {
        return 5;
    };
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new(&program)
        .raw_arg(&args)
        .current_dir(&plan.root)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .status();
    let code = match status {
        Ok(s) => s.code().unwrap_or(1) as u32,
        Err(e) => {
            let _ = writeln!(file, "PowerShell didn't start: {e}\r");
            return 2;
        }
    };
    let _ = writeln!(file, "\r\ninstall.ps1 ended with {code}\r");
    code
}

/// `--check-updates`, which the dock starts once a day when the user wants that: asks GitHub
/// and, when there is a newer version, tells the dock, which says so in a banner. Its exit
/// code.
pub fn daily_command() -> u32 {
    let now = update::now();
    let prefs = update::Update::load();
    if !prefs.due(now) {
        return 0;
    }
    let found = check(&GitHub, prefs.prereleases, now);
    if matches!(found, Err(Problem::Offline(_))) {
        return 1; // the next hour tries again
    }
    let _ = update::Update::change(|u| u.last_check = now);
    let newer = match found {
        Ok(Some(r)) if r.version > installed() => Some(r.version),
        Ok(_) => None,
        Err(_) => return 1,
    };
    let _ = update::set_found(newer.as_ref());
    if newer.is_some()
        && let Some(dock) = crow_win32::Hwnd::find_by_class("CrowShell.Dock")
    {
        dock.post(crow_win32::msg::register(update::FOUND_MESSAGE), 0, 0);
    }
    0
}

/// What a check by hand found is kept as the daily one's is (the dock then doesn't tell of
/// what the user saw already).
pub fn remember(found: &Result<Option<Release>, Problem>, now: u64) {
    if matches!(found, Err(Problem::Offline(_))) {
        return;
    }
    let _ = update::Update::change(|u| u.last_check = now);
    if let Ok(r) = found {
        let newer = r.as_ref().map(|r| &r.version).filter(|v| **v > installed());
        let _ = update::set_found(newer);
        if let Some(v) = newer {
            let _ = update::set_told(v);
        }
    }
}

/// A new flag that stops a download.
pub fn stopper() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// "4.2 MB".
pub fn size(b: u64) -> String {
    let mb = b as f64 / 1e6;
    match mb {
        m if m < 0.1 => format!("{} KB", (b / 1000).max(1)),
        m if m < 100.0 => format!("{m:.1} MB"),
        m => format!("{m:.0} MB"),
    }
}

/// "4.2 MB of 12.3 MB · 1.8 MB/s · 5 s left" (pure; unit tested).
pub fn progress(done: u64, total: u64, speed: f64) -> String {
    let mut s = format!("{} of {}", size(done), size(total));
    if speed >= 1.0 {
        s.push_str(&format!(" \u{B7} {}/s", size(speed as u64)));
        let left = (total.saturating_sub(done) as f64 / speed).ceil() as u64;
        s.push_str(&format!(" \u{B7} {} left", crow_agent::time_text(left)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// GitHub as it would answer, from a list; what was asked is noted.
    struct Fake {
        answers: Vec<(&'static str, Result<Answer, String>)>,
        asked: RefCell<Vec<(String, bool)>>,
    }

    impl Fake {
        fn new(answers: Vec<(&'static str, Result<Answer, String>)>) -> Self {
            Self {
                answers,
                asked: RefCell::default(),
            }
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &str, api: bool) -> Result<Answer, String> {
            self.asked.borrow_mut().push((url.into(), api));
            let a = self.answers.iter().find(|(u, _)| url.ends_with(u));
            a.map_or(Err("nothing made up".into()), |(_, a)| a.clone())
        }
    }

    fn ok(body: &str) -> Result<Answer, String> {
        Ok(Answer {
            status: 200,
            body: body.as_bytes().to_vec(),
            ..Default::default()
        })
    }

    const DIGEST: &str = "a3b1c2d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    /// A release as GitHub's API gives it (fields we don't read included).
    fn release_json(tag: &str, pre: bool, assets: &str) -> String {
        format!(
            r###"{{
  "url": "https://api.github.com/repos/thedarkcr0w/crowshell/releases/1",
  "html_url": "https://github.com/thedarkcr0w/crowshell/releases/tag/{tag}",
  "id": 1, "author": {{"login": "thedarkcr0w", "id": 2}},
  "node_id": "RE_kwDO", "tag_name": "{tag}", "target_commitish": "main",
  "name": "CrowShell {tag}", "draft": false, "prerelease": {pre},
  "created_at": "2026-12-14T09:00:00Z", "published_at": "2026-12-15T10:00:00Z",
  "assets": [{assets}],
  "tarball_url": "https://api.github.com/repos/thedarkcr0w/crowshell/tarball/{tag}",
  "body": "## What's new\r\n\r\n- **Updates** from [GitHub](https://github.com)\r\n- `Files` is faster\r\n<!-- hidden -->"
}}"###
        )
    }

    fn asset(name: &str, size: u64, digest: Option<&str>) -> String {
        let digest = digest.map_or("null".into(), |d| format!("\"{d}\""));
        format!(
            r#"{{"url": "https://api.github.com/repos/thedarkcr0w/crowshell/releases/assets/9",
  "id": 9, "name": "{name}", "label": "", "content_type": "application/zip",
  "state": "uploaded", "size": {size}, "digest": {digest}, "download_count": 3,
  "created_at": "2026-12-15T09:59:00Z",
  "browser_download_url": "https://github.com/thedarkcr0w/crowshell/releases/download/v/{name}"}}"#
        )
    }

    fn zip_with_digest() -> String {
        asset(
            "CrowShell-0.2.0.zip",
            12_345_678,
            Some(&format!("sha256:{}", DIGEST.to_uppercase())),
        )
    }

    #[test]
    fn reads_the_latest_release() {
        let body = release_json("v0.2.0", false, &zip_with_digest());
        let t = Fake::new(vec![("/releases/latest", ok(&body))]);
        let r = check(&t, false, 0).unwrap().unwrap();
        assert_eq!(r.version, Version::parse("0.2.0").unwrap());
        assert_eq!(
            (r.tag.as_str(), r.title.as_str()),
            ("v0.2.0", "CrowShell v0.2.0")
        );
        assert_eq!(r.date, Some((2026, 12, 15)));
        assert_eq!(
            r.notes,
            "What's new\n\n\u{2022} Updates from GitHub\n\u{2022} Files is faster"
        );
        assert!(r.page.ends_with("/releases/tag/v0.2.0"));
        let p = r.package.as_ref().unwrap();
        assert_eq!(
            (p.name.as_str(), p.size),
            ("CrowShell-0.2.0.zip", 12_345_678)
        );
        assert_eq!(p.digest.as_deref(), Some(DIGEST));
        assert!(p.url.starts_with("https://github.com/"));
        assert!(r.checksums.is_none() && r.installable());
        // The API's own headers, and nothing else is asked.
        assert_eq!(
            *t.asked.borrow(),
            [(format!("{API}/releases/latest"), true)]
        );
    }

    #[test]
    fn with_prereleases_the_newest_of_the_list() {
        let list = format!(
            "[{}, {}, {}, {}]",
            release_json("v0.2.0", false, &zip_with_digest()),
            release_json(
                "v0.3.0-beta.2",
                true,
                &asset("CrowShell-0.3.0-beta.2.zip", 5, None)
            ),
            release_json(
                "v0.3.0-beta.10",
                true,
                &asset("CrowShell-0.3.0-beta.10.zip", 5, None)
            ),
            release_json("not-a-version", false, ""),
        );
        let t = Fake::new(vec![("/releases?per_page=30", ok(&list))]);
        let r = check(&t, true, 0).unwrap().unwrap();
        assert_eq!(r.version.to_string(), "0.3.0-beta.10");
        assert!(r.prerelease);
        // No digest and no .sha256: not installable.
        assert!(r.package.is_some() && !r.installable());
        // A draft is never taken.
        let draft =
            release_json("v9.0.0", false, "").replace("\"draft\": false", "\"draft\": true");
        let t = Fake::new(vec![("per_page=30", ok(&format!("[{draft}]")))]);
        assert_eq!(check(&t, true, 0), Ok(None));
        let t = Fake::new(vec![("per_page=30", ok("[]"))]);
        assert_eq!(check(&t, true, 0), Ok(None));
        let t = Fake::new(vec![("per_page=30", ok("{}"))]);
        assert_eq!(check(&t, true, 0), Err(Problem::Unreadable));
    }

    #[test]
    fn a_release_without_our_package_or_with_a_sha256_file() {
        let other = asset("Source.tar.gz", 10, None);
        let t = Fake::new(vec![("latest", ok(&release_json("v0.2.0", false, &other)))]);
        let r = check(&t, false, 0).unwrap().unwrap();
        assert!(r.package.is_none() && !r.installable());
        // The .sha256 file instead of a digest.
        let two = format!(
            "{}, {}",
            asset("CrowShell-0.2.0.zip", 100, None),
            asset("CrowShell-0.2.0.zip.sha256", 90, None)
        );
        let t = Fake::new(vec![("latest", ok(&release_json("v0.2.0", false, &two)))]);
        let r = check(&t, false, 0).unwrap().unwrap();
        assert_eq!(r.package.as_ref().unwrap().digest, None);
        assert_eq!(
            r.checksums.as_ref().unwrap().name,
            "CrowShell-0.2.0.zip.sha256"
        );
        assert!(r.installable());
        // A package named for another version, when it is the only one.
        let odd = asset("CrowShell-0.2.zip", 100, Some(&format!("sha256:{DIGEST}")));
        let t = Fake::new(vec![("latest", ok(&release_json("v0.2.0", false, &odd)))]);
        let r = check(&t, false, 0).unwrap().unwrap();
        assert_eq!(r.package.unwrap().name, "CrowShell-0.2.zip");
    }

    #[test]
    fn says_what_went_wrong() {
        let answer = |status, left, reset, retry| {
            Ok(Answer {
                status,
                body: br#"{"message": "x"}"#.to_vec(),
                limit_left: left,
                limit_reset: reset,
                retry_after: retry,
            })
        };
        let at = |a: Result<Answer, String>| check(&Fake::new(vec![("latest", a)]), false, 1000);
        assert_eq!(at(answer(404, None, None, None)), Err(Problem::NoReleases));
        let p = Problem::NoReleases.words(0);
        assert!(
            p.contains("no release of CrowShell yet") && p.contains("private"),
            "{p}"
        );
        assert_eq!(
            at(answer(403, Some(0), Some(5000), None)),
            Err(Problem::Limited(Some(5000)))
        );
        assert_eq!(
            at(answer(429, None, None, Some(60))),
            Err(Problem::Limited(Some(1060)))
        );
        assert_eq!(
            at(answer(429, None, None, None)),
            Err(Problem::Limited(None))
        );
        let w = Problem::Limited(Some(1000 + 12 * 60)).words(1000);
        assert!(
            w.contains("Try again after") && w.ends_with("(in 12 minutes)"),
            "{w}"
        );
        assert!(Problem::Limited(None).words(0).ends_with("in an hour"));
        // Forbidden for another reason.
        assert_eq!(
            at(answer(403, Some(10), None, None)),
            Err(Problem::Refused(403))
        );
        assert_eq!(
            at(answer(500, None, None, None)),
            Err(Problem::Refused(500))
        );
        let offline = Err("its name isn't known: is this PC online?".to_string());
        let p = at(offline).unwrap_err();
        assert_eq!(
            p.words(0),
            "GitHub can't be reached: its name isn't known: is this PC online?"
        );
        assert_eq!(at(ok("<html>")), Err(Problem::Unreadable));
        assert_eq!(at(ok("{\"tag_name\": 5}")), Err(Problem::Unreadable));
        // The latest that is a pre-release (it never is) is not offered.
        let pre = release_json("v0.3.0-rc.1", true, &zip_with_digest());
        assert_eq!(at(ok(&pre)), Ok(None));
    }

    #[test]
    fn checksums_must_match() {
        assert_eq!(
            digest(&format!("sha256:{}", DIGEST.to_uppercase())),
            Some(DIGEST.into())
        );
        assert_eq!(digest(&format!("sha512:{DIGEST}")), None);
        assert_eq!(digest("sha256:abc"), None);
        assert_eq!(digest(DIGEST), None);
        let file = format!("{}  CrowShell-0.2.0.zip\r\n", DIGEST.to_uppercase());
        assert_eq!(sum_in(&file, "CrowShell-0.2.0.zip"), Some(DIGEST.into()));
        assert_eq!(
            sum_in(
                &format!("{DIGEST} *crowshell-0.2.0.zip"),
                "CrowShell-0.2.0.zip"
            ),
            Some(DIGEST.into())
        );
        assert_eq!(sum_in(DIGEST, "x"), Some(DIGEST.into()));
        assert_eq!(
            sum_in(&format!("{DIGEST}  Other.zip"), "CrowShell-0.2.0.zip"),
            None
        );
        assert_eq!(sum_in("nonsense", "x"), None);
        let other = "0".repeat(64);
        assert_eq!(expected(Some(DIGEST), None), Ok(DIGEST.into()));
        assert_eq!(expected(None, Some(DIGEST)), Ok(DIGEST.into()));
        assert_eq!(
            expected(Some(DIGEST), Some(&DIGEST.to_uppercase())),
            Ok(DIGEST.into())
        );
        assert!(
            expected(Some(DIGEST), Some(&other))
                .unwrap_err()
                .contains("disagree")
        );
        assert!(expected(None, None).unwrap_err().contains("no SHA-256"));
    }

    #[test]
    fn notes_as_plain_text() {
        let md = "# CrowShell 0.2.0\n\nSome **bold** and __strong__ and ~~old~~ words, `code`.\n\n\n\
                  ## Fixed\n* one [link](https://x.y/a_(b)) here\n  - nested ![pic](p.png)\n\
                  1. first\n> quoted &amp; kept\n---\n```\nlet x = 1;\n```\n<!-- a\nlong comment -->after\n\
                  #hashtag stays\n- [x] done";
        assert_eq!(
            plain(md),
            "CrowShell 0.2.0\n\nSome bold and strong and old words, code.\n\nFixed\n\
             \u{2022} one link here\n  \u{2022} nested\n1. first\nquoted & kept\n\n    let x = 1;\n\
             after\n#hashtag stays\n\u{2022} done"
        );
        let long = "word ".repeat(2000);
        let cut = plain(&format!("{long}\n{long}"));
        assert!(cut.ends_with('\u{2026}') && cut.chars().count() <= MOST_NOTES + 2);
        assert_eq!(plain(""), "");
        assert_eq!(
            plain("[not a link] and ! alone ["),
            "[not a link] and ! alone ["
        );
    }

    #[test]
    fn only_other_versions_are_cleaned_away() {
        let names: Vec<String> = [
            "CrowShell-0.1.0.zip",
            "CrowShell-0.1.0",
            "install-0.1.0.log",
            "CrowShell-0.2.0.zip",
            "CrowShell-0.2.0.zip.part",
            "CrowShell-0.2.0",
            "install-0.2.0.log",
            "CrowShell-0.2.0-beta.zip",
            "found",
            "told",
        ]
        .map(String::from)
        .to_vec();
        let gone = stale(&names, &Version::parse("0.2.0").unwrap());
        assert_eq!(
            gone,
            [
                "CrowShell-0.1.0.zip",
                "CrowShell-0.1.0",
                "install-0.1.0.log",
                "CrowShell-0.2.0",
                "install-0.2.0.log",
                "CrowShell-0.2.0-beta.zip"
            ]
        );
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("crow-updater-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn package(root: &Path) {
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("install.ps1"), "# install").unwrap();
        std::fs::write(root.join("bin").join("crowshell.exe"), "MZ").unwrap();
    }

    #[test]
    fn the_plan_runs_install_ps1_with_the_programs_only() {
        let dir = temp("plan");
        let log = dir.join("install-0.2.0.log");
        assert!(Plan::of(&dir, &log).is_err());
        // As make-release.ps1 packs it: one folder.
        let root = dir.join("CrowShell-0.2.0");
        package(&root);
        let plan = Plan::of(&dir, &log).unwrap();
        assert_eq!(plan.root, root);
        assert_eq!(plan.version(), None);
        std::fs::write(root.join("version.txt"), "0.2.0\r\n").unwrap();
        assert_eq!(plan.version(), Version::parse("0.2.0"));
        let args = plan.arguments();
        let script = root.join("install.ps1");
        let bin = root.join("bin");
        assert_eq!(
            args,
            format!(
                "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{}\" -From \"{}\"",
                script.display(),
                bin.display()
            )
        );
        // The user's settings stay; Task Manager's place is install.ps1's own business.
        assert!(!args.contains("-Settings") && !args.contains("-TaskManager"));
        assert!(!args.contains("-NoStart") && !args.contains("-Uninstall"));
        assert!(
            Plan::powershell()
                .to_ascii_lowercase()
                .ends_with(r"\windowspowershell\v1.0\powershell.exe")
        );
        let line = plan.command_line(r"C:\Programs\crowshell-settings.exe");
        assert_eq!(
            line,
            format!(
                "\"C:\\Programs\\crowshell-settings.exe\" {INSTALL_FLAG} \"{}\" \"{}\"",
                root.display(),
                log.display()
            )
        );
        // Unpacked flat, it is found too; two of them are refused.
        let flat = temp("flat");
        package(&flat);
        assert_eq!(Plan::of(&flat, &log).unwrap().root, flat);
        package(&dir.join("another"));
        assert!(Plan::of(&dir, &log).unwrap_err().contains("more than one"));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(flat);
    }

    #[test]
    fn never_an_older_or_equal_one_unless_asked() {
        let mut r = check(
            &Fake::new(vec![(
                "latest",
                ok(&release_json(
                    &format!("v{}", installed()),
                    false,
                    &zip_with_digest(),
                )),
            )]),
            false,
            0,
        )
        .unwrap()
        .unwrap();
        r.package.as_mut().unwrap().name = format!("CrowShell-{}.zip", installed());
        let said = RefCell::new(Vec::new());
        let stop = AtomicBool::new(false);
        let t = Fake::new(Vec::new());
        get_and_install(&t, &r, false, &stop, &|s| said.borrow_mut().push(s));
        assert_eq!(
            *said.borrow(),
            [Said::Failed(
                "This version is not newer than the one installed".into()
            )]
        );
        // Nothing was asked of GitHub, nothing downloaded.
        assert!(t.asked.borrow().is_empty());
    }

    #[test]
    fn how_far_it_is() {
        assert_eq!(progress(4_200_000, 12_300_000, 0.0), "4.2 MB of 12.3 MB");
        assert_eq!(
            progress(4_200_000, 12_300_000, 1_800_000.0),
            "4.2 MB of 12.3 MB \u{B7} 1.8 MB/s \u{B7} 5 s left"
        );
        assert_eq!(size(500), "1 KB");
        assert_eq!(size(250_000_000), "250 MB");
    }
}
