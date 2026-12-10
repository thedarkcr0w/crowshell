//! File search for the launcher, on a worker thread.
//!
//! Uses the Windows Search index when its service runs (`crow_win32::index`). When it does
//! not (the service is often disabled, and CrowShell never changes services), the worker keeps
//! its own in-memory list of file and folder names under the user's folders, read with the
//! fast folder reader. The list is built the first time files are searched (never at dock
//! start, so nothing is indexed for someone who never searches files: spec §7, no always-on
//! indexer), and rebuilt when the launcher opens or a query comes and it is older than
//! [`STALE`]; it is never refreshed on a timer. Names share one buffer, so the list costs
//! about 40 bytes per name (around 10 MB at the cap). It is let go once it is stale and nobody
//! searched since: it would be read again anyway.
//!
//! Matching and ranking are the same for both sources: every typed word must appear in the
//! name; names that start with the query beat word starts, which beat other substrings; recent
//! files and shallow paths get a small bonus.
//!
//! The launcher sends [`Request`]s and the worker answers with [`Results`] for the latest
//! query only (older queries waiting in the channel are skipped).

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crow_win32::Win;
use crow_win32::files::{self, ATTR_DIRECTORY, ATTR_HIDDEN, ATTR_REPARSE_POINT, ATTR_SYSTEM};
use crow_win32::shell::Bgra;

use crate::search;

/// How many files a query returns at most.
pub const MAX_RESULTS: usize = 30;
/// Rebuild the local name list when the launcher opens and it is older than this.
const STALE: Duration = Duration::from_secs(10 * 60);
/// Upper bound on names kept in memory.
const MAX_ENTRIES: usize = 250_000;
const MAX_DEPTH: usize = 24;

pub enum Request {
    Query(String),
    /// The launcher opened: rebuild the local list if it is stale.
    Refresh,
}

pub struct Hit {
    pub path: String,
    pub name: String,
    pub icon: Option<Bgra>,
}

pub struct Results {
    pub query: String,
    pub hits: Vec<Hit>,
    /// Why files cannot be searched at all, shown instead of "no results".
    pub unavailable: Option<String>,
}

/// One name in the local list (16 bytes; the name itself is in [`LocalList::names`]).
struct Entry {
    dir: u32,
    name_at: u32,
    name_len: u16,
    folder: bool,
    depth: u8,
    /// Last write, in whole days since 1601.
    day: u32,
}

/// File and folder names under the user's folders, with their folders' full paths.
#[derive(Default)]
struct LocalList {
    dirs: Vec<String>,
    entries: Vec<Entry>,
    names: String,
    built: Option<Instant>,
}

/// FILETIME units (100 ns) in a day.
const DAY: i64 = 864_000_000_000;

/// Folders never worth searching: caches, dependency trees and build output.
fn skip_folder(name: &str, siblings_have_cargo: bool) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with('.')
        || n.starts_with('$')
        || matches!(
            n.as_str(),
            "appdata"
                | "node_modules"
                | "__pycache__"
                | "site-packages"
                | "venv"
                | "bower_components"
                | "vendor"
                | "third_party"
        )
        || (n == "target" && siblings_have_cargo)
}

impl LocalList {
    fn build() -> Self {
        // The known folders come first and the rest of the profile last, so the folders people
        // keep files in are read in full before the cap could be reached elsewhere.
        let mut roots: Vec<String> = Vec::new();
        use files::Known;
        for k in [
            Known::Desktop,
            Known::Documents,
            Known::Downloads,
            Known::Pictures,
            Known::Music,
            Known::Videos,
            Known::Profile,
        ] {
            if let Some(p) = files::known_folder(k)
                && !roots.iter().any(|r| r.eq_ignore_ascii_case(&p))
            {
                roots.push(p);
            }
        }
        let root_set: Vec<String> = roots.iter().map(|r| r.to_lowercase()).collect();
        let mut list = LocalList::default();
        let mut reader = files::DirReader::new();
        // One root after another, breadth first within each: shallow names before deep ones.
        let mut queue: std::collections::VecDeque<(u32, u8)> = Default::default();
        let mut pending = roots.into_iter();
        let mut children: Vec<(String, u32, i64)> = Vec::new();
        while let Some((dir, depth)) = queue.pop_front().or_else(|| {
            let r = pending.next()?;
            list.dirs.push(r);
            Some(((list.dirs.len() - 1) as u32, 0))
        }) {
            if list.entries.len() >= MAX_ENTRIES {
                break;
            }
            let path = list.dirs[dir as usize].clone();
            let mut wide: Vec<u16> = format!("\\\\?\\{path}").encode_utf16().collect();
            wide.push(0);
            children.clear();
            let read = reader.read(&wide, |e| {
                if e.attributes & (ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
                    return;
                }
                children.push((String::from_utf16_lossy(e.name), e.attributes, e.modified));
            });
            if read.is_err() {
                continue; // unreadable folder (access denied): its name was already listed
            }
            let cargo = children
                .iter()
                .any(|(n, a, _)| a & ATTR_DIRECTORY == 0 && n.eq_ignore_ascii_case("Cargo.toml"));
            for (name, attrs, modified) in children.drain(..) {
                let folder = attrs & ATTR_DIRECTORY != 0;
                if folder && skip_folder(&name, cargo) {
                    continue;
                }
                let full = format!("{path}\\{name}");
                if folder && root_set.contains(&full.to_lowercase()) {
                    continue; // a known folder inside the profile: read as its own root
                }
                if folder
                    && attrs & ATTR_REPARSE_POINT == 0
                    && (depth as usize) < MAX_DEPTH
                    && list.dirs.len() < u32::MAX as usize
                {
                    list.dirs.push(full);
                    queue.push_back(((list.dirs.len() - 1) as u32, depth + 1));
                }
                let (Ok(name_at), Ok(name_len)) =
                    (u32::try_from(list.names.len()), u16::try_from(name.len()))
                else {
                    break;
                };
                list.names.push_str(&name);
                list.entries.push(Entry {
                    dir,
                    name_at,
                    name_len,
                    folder,
                    depth,
                    day: (modified.max(0) / DAY) as u32,
                });
            }
        }
        list.entries.shrink_to_fit();
        list.names.shrink_to_fit();
        list.dirs.shrink_to_fit();
        list.built = Some(Instant::now());
        list
    }

    fn name(&self, e: &Entry) -> &str {
        let at = e.name_at as usize;
        &self.names[at..at + e.name_len as usize]
    }

    fn search(&self, query: &str, now: i64) -> Vec<(String, String, bool)> {
        let words = query_words(query);
        if words.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| contains_all(self.name(e), &words))
            .map(|(i, e)| {
                let age = now / DAY - e.day as i64;
                (rank(self.name(e), query, e.folder, Some(age), e.depth), i)
            })
            .collect();
        let best = |a: &(i64, usize), b: &(i64, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        if scored.len() > MAX_RESULTS {
            scored.select_nth_unstable_by(MAX_RESULTS, best);
            scored.truncate(MAX_RESULTS);
        }
        scored.sort_unstable_by(best);
        scored
            .into_iter()
            .map(|(_, i)| {
                let e = &self.entries[i];
                let dir = &self.dirs[e.dir as usize];
                let name = self.name(e);
                (format!("{dir}\\{name}"), name.to_string(), e.folder)
            })
            .collect()
    }
}

/// The lowercase words of a query.
pub fn query_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Whether `name` contains every word (case-insensitive).
pub fn contains_all(name: &str, words: &[String]) -> bool {
    if name.is_ascii() {
        words.iter().all(|w| {
            w.is_ascii()
                && name
                    .as_bytes()
                    .windows(w.len())
                    .any(|win| win.eq_ignore_ascii_case(w.as_bytes()))
        })
    } else {
        let lower = name.to_lowercase();
        words.iter().all(|w| lower.contains(w.as_str()))
    }
}

/// Higher is better. `age` is days since the last write, when known.
fn rank(name: &str, query: &str, folder: bool, age: Option<i64>, depth: u8) -> i64 {
    // Match against the name without its extension first: "report" should rank
    // "report.pdf" as a prefix match.
    let stem = match name.rsplit_once('.') {
        Some((s, _)) if !folder && !s.is_empty() => s,
        _ => name,
    };
    let base = search::score(stem, query)
        .or_else(|| search::score(name, query))
        .unwrap_or(100) as i64;
    let exact = stem.eq_ignore_ascii_case(query.trim()) as i64 * 60;
    let recency = match age {
        Some(d) if d <= 2 => 90,
        Some(d) if d <= 14 => 60,
        Some(d) if d <= 90 => 25,
        _ => 0,
    };
    base + exact + recency - (depth as i64 * 10).min(100) + folder as i64 * 10
}

/// The current time as a FILETIME.
fn filetime_now() -> i64 {
    let since_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (since_unix.as_secs() as i64 + 11_644_473_600) * 10_000_000
}

enum Source {
    Index(crow_win32::index::Index),
    Local(LocalList),
}

/// Icons: one per file type, except types whose files carry their own (programs, shortcuts).
struct Icons {
    px: u32,
    by_type: HashMap<String, Option<Bgra>>,
}

impl Icons {
    fn get(&mut self, path: &str, name: &str, folder: bool) -> Option<Bgra> {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let own = folder
            || matches!(
                ext.as_str(),
                "exe" | "lnk" | "ico" | "url" | "msc" | "appref-ms"
            );
        if own {
            return files::icon(path, self.px);
        }
        self.by_type
            .entry(ext)
            .or_insert_with(|| files::icon(path, self.px))
            .clone()
    }
}

/// Starts the worker; it ends when the launcher drops its sender.
pub fn start(win: Win, msg: u32, icon_px: u32, rx: Receiver<Request>, tx: Sender<Results>) {
    let spawned = std::thread::Builder::new()
        .name("launcher-files".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            // Chosen at the first query, not before: nothing is read for someone who never
            // searches files.
            let mut source: Option<Source> = None;
            let mut icons = Icons {
                px: icon_px,
                by_type: HashMap::new(),
            };
            loop {
                let holds = !icons.by_type.is_empty()
                    || matches!(&source, Some(Source::Local(list)) if list.built.is_some());
                let first = if holds {
                    rx.recv_timeout(STALE)
                } else {
                    rx.recv().map_err(RecvTimeoutError::from)
                };
                let first = match first {
                    Ok(first) => first,
                    Err(RecvTimeoutError::Timeout) => {
                        icons.by_type = HashMap::new();
                        if let Some(Source::Local(list)) = &mut source {
                            *list = LocalList::default(); // as good as stale
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // Only the newest query matters; a refresh anywhere in the queue counts.
                let mut refresh = false;
                let mut query = None;
                for r in std::iter::once(first).chain(rx.try_iter()) {
                    match r {
                        Request::Refresh => refresh = true,
                        Request::Query(q) => query = Some(q),
                    }
                }
                let stale = matches!(
                    &source,
                    Some(Source::Local(list)) if list.built.is_none_or(|t| t.elapsed() > STALE)
                );
                if stale && (refresh || query.is_some()) {
                    source = Some(Source::Local(LocalList::build()));
                }
                let Some(query) = query else { continue };
                let source = source.get_or_insert_with(|| match crow_win32::index::Index::open() {
                    Ok(index) if index.search("a", 1).is_ok() => Source::Index(index),
                    _ => Source::Local(LocalList::build()),
                });
                let (found, unavailable) = match &*source {
                    Source::Index(index) => match index.search(&query, MAX_RESULTS * 2) {
                        Ok(hits) => (rank_index_hits(hits, &query), None),
                        Err(e) => (Vec::new(), Some(format!("Windows Search: {}", e.message()))),
                    },
                    Source::Local(list) => (list.search(&query, filetime_now()), None),
                };
                let hits = found
                    .into_iter()
                    .map(|(path, name, folder)| Hit {
                        icon: icons.get(&path, &name, folder),
                        path,
                        name,
                    })
                    .collect();
                if tx
                    .send(Results {
                        query,
                        hits,
                        unavailable,
                    })
                    .is_err()
                {
                    break;
                }
                win.post(msg, 0, 0);
            }
        });
    if let Err(e) = spawned {
        eprintln!("could not start the file search worker: {e}");
    }
}

/// Re-ranks the indexer's hits with the same rules as the local list (no dates or depth: the
/// indexer's own rank decides ties).
fn rank_index_hits(hits: Vec<crow_win32::index::Hit>, query: &str) -> Vec<(String, String, bool)> {
    let words = query_words(query);
    let mut v: Vec<(i64, usize, crow_win32::index::Hit)> = hits
        .into_iter()
        .filter(|h| {
            let p = h.path.to_ascii_lowercase();
            !p.contains("\\appdata\\") && !h.name.to_ascii_lowercase().ends_with(".lnk")
        })
        .filter(|h| contains_all(&h.name, &words))
        .enumerate()
        .map(|(i, h)| (rank(&h.name, query, h.folder, None, 0), i, h))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter()
        .take(MAX_RESULTS)
        .map(|(_, _, h)| (h.path, h.name, h.folder))
        .collect()
}

/// Synchronous search for `--snapshot-launcher`.
pub fn search_now(query: &str, icon_px: u32) -> (Vec<Hit>, Option<String>) {
    let found = match crow_win32::index::Index::open() {
        Ok(index) => match index.search(query, MAX_RESULTS * 2) {
            Ok(h) => rank_index_hits(h, query),
            Err(_) => LocalList::build().search(query, filetime_now()),
        },
        Err(_) => LocalList::build().search(query, filetime_now()),
    };
    let mut icons = Icons {
        px: icon_px,
        by_type: HashMap::new(),
    };
    let hits = found
        .into_iter()
        .map(|(path, name, folder)| Hit {
            icon: icons.get(&path, &name, folder),
            path,
            name,
        })
        .collect();
    (hits, None)
}

#[cfg(test)]
mod tests {
    use super::{contains_all, query_words, rank, skip_folder};

    #[test]
    fn every_word_must_appear() {
        let w = query_words("Tax  2024");
        assert!(contains_all("2024 tax return.pdf", &w));
        assert!(contains_all("TAXES-2024.xlsx", &w));
        assert!(!contains_all("tax return.pdf", &w));
        assert!(contains_all("Résumé.docx", &query_words("rés")));
    }

    #[test]
    fn prefix_and_recent_rank_higher() {
        let (old, new) = (Some(400), Some(1));
        let prefix = rank("report.pdf", "report", false, old, 2);
        let inside = rank("annual report.pdf", "report", false, old, 2);
        assert!(prefix > inside, "{prefix} {inside}");
        let recent = rank("annual report.pdf", "report", false, new, 2);
        assert!(recent > inside);
        // An exact name beats a longer prefix match.
        assert!(
            rank("notes.txt", "notes", false, old, 3)
                > rank("notes old.txt", "notes", false, old, 3)
        );
        // Shallow beats deep for the same name.
        assert!(
            rank("notes.txt", "notes", false, old, 1) > rank("notes.txt", "notes", false, old, 9)
        );
    }

    #[test]
    fn skips_caches_and_build_output() {
        assert!(skip_folder("node_modules", false));
        assert!(skip_folder(".git", false));
        assert!(skip_folder("AppData", false));
        assert!(skip_folder("target", true));
        assert!(!skip_folder("target", false));
        assert!(!skip_folder("Projects", false));
    }

    /// Builds the real list (machine dependent): `cargo test -p crowshell-shell -- --ignored`.
    #[test]
    #[ignore]
    fn builds_and_searches_the_local_list() {
        let t = std::time::Instant::now();
        let list = super::LocalList::build();
        let bytes = list.entries.capacity() * size_of::<super::Entry>()
            + list.names.capacity()
            + list
                .dirs
                .iter()
                .map(|d| d.capacity() + 24 + 16)
                .sum::<usize>();
        println!(
            "{} names in {} folders, {:?}, about {:.1} MB",
            list.entries.len(),
            list.dirs.len(),
            t.elapsed(),
            bytes as f64 / 1e6
        );
        for q in ["read", "cargo", "screenshot"] {
            let t = std::time::Instant::now();
            let r = list.search(q, super::filetime_now());
            println!("{q}: {} in {:?}", r.len(), t.elapsed());
            for (p, _, f) in r.iter().take(4) {
                println!("  {p}{}", if *f { " [folder]" } else { "" });
            }
        }
    }
}
