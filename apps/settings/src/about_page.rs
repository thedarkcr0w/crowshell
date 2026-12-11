//! Settings > About: what CrowShell is, who makes it, where to say that something is wrong or
//! to support it, and whose it is.

use crow_config::Settings;
use crow_win32::{Win, shell};

use crate::page::{Group, Note, Row, Source, button};

const AUTHOR: &str = "https://github.com/thedarkcr0w";
const CODE: &str = "https://github.com/thedarkcr0w/crowshell";
const ISSUES: &str = "https://github.com/thedarkcr0w/crowshell/issues";
const KO_FI: &str = "https://ko-fi.com/darkcr0w";
const LICENSE: &str = "https://creativecommons.org/licenses/by-nc-sa/4.0/";
/// What the buttons open, by their ids.
const PAGES: [&str; 5] = [AUTHOR, CODE, ISSUES, KO_FI, LICENSE];
const COPYRIGHT: &str = "Copyright © 2026 thedarkcr0w";

pub struct AboutPage;

/// A button for one of [`PAGES`].
fn page(label: &str, page: &str) -> Vec<crate::page::Button> {
    let id = PAGES.iter().position(|p| *p == page).unwrap_or_default();
    vec![button(label, id)]
}

impl Source for AboutPage {
    fn groups(&mut self) -> Vec<Group> {
        let file = Settings::path().map(|p| p.display().to_string());
        let build = if cfg!(debug_assertions) {
            "Debug"
        } else {
            "Release"
        };
        vec![
            Group::new(
                "",
                vec![
                    Row::new(
                        '\u{E946}',
                        format!("CrowShell {}", env!("CARGO_PKG_VERSION")),
                        "A native Rust desktop for Windows 11: dock, launcher, Files, Tasks, \
                         Settings",
                    )
                    .detail("No web runtime: every surface is Win32 + Direct2D")
                    .with(page("Source code", CODE)),
                    Row::new(
                        '\u{E8A5}',
                        "Settings file",
                        file.unwrap_or_else(|| "Unavailable".into()),
                    )
                    .detail(format!("{build} build")),
                ],
            ),
            Group::new(
                "Made by",
                vec![
                    Row::new('\u{E77B}', "thedarkcr0w", "Vladimir Čotrić")
                        .with(page("GitHub", AUTHOR)),
                    Row::new(
                        '\u{EBE8}',
                        "Report an issue",
                        "Something broken or missing? Say so on CrowShell's GitHub page",
                    )
                    .with(page("Report an issue", ISSUES)),
                    Row::new('\u{EB51}', "Support CrowShell", "ko-fi.com/darkcr0w")
                        .with(page("Ko-fi", KO_FI)),
                ],
            ),
            Group::new(
                "Copyright",
                vec![
                    Row::new(
                        '\u{E72E}',
                        COPYRIGHT,
                        "All rights reserved subject to the CC BY-NC-SA 4.0 license",
                    )
                    .with(page("License", LICENSE)),
                ],
            ),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let e = shell::open(PAGES.get(id)?).err()?;
        Some((format!("Can't open it: {}", e.message()), true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_opens_its_page() {
        let groups = AboutPage.groups();
        let rows = groups.iter().flat_map(|g| &g.rows);
        let ids: Vec<usize> = rows.flat_map(|r| &r.buttons).map(|b| b.id).collect();
        let pages: Vec<&str> = ids.iter().map(|i| PAGES[*i]).collect();
        assert_eq!(pages, [CODE, AUTHOR, ISSUES, KO_FI, LICENSE]);
    }
}
