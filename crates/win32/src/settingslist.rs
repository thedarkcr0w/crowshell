//! What Windows calls its settings: the list that the search of its own Settings reads
//! (`C:\Windows\ImmersiveControlPanel\Settings\*.xml`), in the user's language, with the other
//! words people type. Read for the search box of CrowShell's Settings only. Takes about half
//! a second: worker threads.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shloadindirectstring>

use std::collections::HashMap;

use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::PCWSTR;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    /// Windows' name of the setting ("Display_MainMonitor").
    pub id: String,
    /// The page it is on ("PCSystemDisplay"), or a part of Control Panel by its class.
    pub pages: Vec<String>,
    pub title: String,
    /// Other words for it, lowercase.
    pub words: String,
}

/// What is between `<tag>` and `</tag>`.
fn inside<'a>(s: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let parts = s.split(open.as_str()).skip(1);
    parts
        .filter_map(|p| Some(p[..p.find(close.as_str())?].trim()))
        .collect()
}

/// The settings of one file: what names them, and where their names are. (Pure; unit tested.)
fn parse(xml: &str) -> Vec<Setting> {
    let first = |c: &str, tag: &str| inside(c, tag).first().map(|s| s.to_string());
    inside(xml, "SearchableContent")
        .into_iter()
        .filter_map(|c| {
            let id = first(c, "Filename")?;
            let id = id.trim_start_matches("AAA_").trim_start_matches("aaa_");
            let id = id.trim_start_matches("SystemSettings_");
            let page = |p: &str| p.trim_start_matches("SettingsPage").to_string();
            Some(Setting {
                id: id.to_string(),
                pages: inside(c, "PageID").into_iter().map(page).collect(),
                title: first(c, "Description")?,
                words: first(c, "HighKeywords").unwrap_or_default(),
            })
        })
        .collect()
}

/// The text behind "@{...}" or "@file.dll,-1".
fn resolve(name: &str) -> Option<String> {
    if !name.starts_with('@') {
        return Some(name.to_string()).filter(|n| !n.is_empty());
    }
    let w = crate::wide(name);
    let mut buf = vec![0u16; 4096];
    // SAFETY: a NUL-terminated string; the buffer's length travels with it.
    let r = unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None) };
    let n = buf.iter().position(|c| *c == 0)?;
    (r.is_ok() && n > 0).then(|| String::from_utf16_lossy(&buf[..n]).trim().to_string())
}

/// All of them; none where Windows keeps its list elsewhere.
pub fn read() -> Vec<Setting> {
    let dir = crate::startup::expand_env(r"%SystemRoot%\ImmersiveControlPanel\Settings");
    let mut all: HashMap<String, Setting> = HashMap::new();
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(xml) = std::fs::read_to_string(f.path()) else {
            continue;
        };
        for s in parse(&xml) {
            // Not every file says where it is.
            let pages = s.pages.clone();
            let known = all.entry(s.id.clone()).or_insert(s);
            if known.pages.is_empty() {
                known.pages = pages;
            }
        }
    }
    let mut out: Vec<Setting> = all
        .into_values()
        .filter_map(|s| {
            Some(Setting {
                title: resolve(&s.title)?,
                words: resolve(&s.words).unwrap_or_default().to_lowercase(),
                ..s
            })
        })
        .collect();
    out.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list() {
        let xml = "<PCSettings><SearchableContent><Filename>AAA_SystemSettings_A_B</Filename>\
                   <SettingIdentity><SettingPaths><Path><PageID>SettingsPageAudio</PageID>\
                   </Path></SettingPaths></SettingIdentity><SettingInformation>\
                   <Description>Sound</Description><HighKeywords>loud;Mute</HighKeywords>\
                   </SettingInformation></SearchableContent>\
                   <SearchableContent><Filename>x</Filename></SearchableContent></PCSettings>";
        let v = parse(xml);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].id.as_str(), v[0].title.as_str()), ("A_B", "Sound"));
        assert_eq!(v[0].pages, ["Audio"]);
        assert_eq!(resolve("Sound").as_deref(), Some("Sound"));
        assert_eq!(resolve(""), None);
    }

    /// Reads only.
    #[test]
    #[ignore]
    fn reads_this_windows() {
        let t = std::time::Instant::now();
        let v = read();
        println!("{} in {:?}", v.len(), t.elapsed());
        assert!(v.len() > 500);
    }
}
