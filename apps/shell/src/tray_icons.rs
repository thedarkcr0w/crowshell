//! Icons of the notification area that always stand on the dock, beside the arrow that opens
//! the others: those of the apps the user chose in Settings > Dock (`dock.tray_apps`). They
//! are the tray host's (ADR-0004), so a click, a double click, the middle button and the right
//! one go to the app, which shows its own menu.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crow_config::trayapps;
use crow_render::Image;
use crow_win32::trayhost::Click;
use crow_win32::{Win, inputprefs, process};

use crate::{App, dock};

/// An icon on the dock.
pub struct TrayIcon {
    pub id: u64,
    look: u64,
    pub tip: String,
    pub image: Option<Image>,
}

#[derive(Default)]
pub struct Tray {
    /// The program of each process that has icons.
    programs: HashMap<u32, Option<String>>,
    /// Programs that Settings knows of already.
    seen: HashSet<String>,
    /// The icon clicked last, and when.
    last: Option<(u64, Instant)>,
}

/// A name for an icon: the first line of its tooltip, or its program's.
pub fn name_of(tip: &str, program: Option<&str>) -> String {
    tip.lines()
        .next()
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .or_else(|| program.and_then(process::file_description))
        .unwrap_or_else(|| "App".into())
}

impl App {
    /// Whether the icons of this program stand on the dock.
    pub(crate) fn on_dock_icon(&self, program: Option<&str>) -> bool {
        let chosen = &self.settings.tray_apps;
        !chosen.is_empty()
            && self.settings.bar.cards.shows(crow_config::bar::Card::Icons)
            && program.is_some_and(|p| {
                let key = trayapps::key(p);
                chosen.iter().any(|c| c.eq_ignore_ascii_case(&key))
            })
    }

    /// The icons or the choice of them changed.
    pub(crate) fn refresh_tray_icons(&mut self, win: Win) {
        let icons = self
            .tray_host
            .as_ref()
            .map(|h| h.icons())
            .unwrap_or_default();
        self.tray
            .programs
            .retain(|pid, _| icons.iter().any(|i| i.pid == *pid));
        for i in &icons {
            if self.tray.programs.contains_key(&i.pid) {
                continue;
            }
            let program = process::image_path(i.pid).ok();
            if let Some(p) = &program
                && self.tray.seen.insert(trayapps::key(p))
            {
                // For Settings to choose from.
                let name = process::file_description(p).unwrap_or_else(|| name_of(&i.tip, None));
                if let Err(e) = trayapps::add(p, &name) {
                    eprintln!("tray app not noted: {e}");
                }
            }
            self.tray.programs.insert(i.pid, program);
        }
        let mut old = core::mem::take(&mut self.dock.tray);
        let before: Vec<(u64, u64)> = old.iter().map(|i| (i.id, i.look)).collect();
        for i in icons {
            let program = self.tray.programs.get(&i.pid).cloned().flatten();
            if !self.on_dock_icon(program.as_deref()) {
                continue;
            }
            let at = old.iter().position(|o| o.id == i.id && o.look == i.look);
            let image = match at {
                Some(at) => old.swap_remove(at).image,
                None => self.tray_host.as_ref().and_then(|h| {
                    h.with_icon(i.id, |icon| self.dock.renderer.image_from_icon(icon).ok())
                        .flatten()
                }),
            };
            let first = name_of(&i.tip, program.as_deref());
            self.dock.tray.push(TrayIcon {
                id: i.id,
                look: i.look,
                // The tooltip's own lines on one.
                tip: if i.tip.trim().is_empty() {
                    first
                } else {
                    i.tip.lines().collect::<Vec<_>>().join("  \u{00B7}  ")
                },
                image,
            });
        }
        let now: Vec<(u64, u64)> = self.dock.tray.iter().map(|i| (i.id, i.look)).collect();
        if now.len() != before.len() {
            self.place(win);
        } else if now != before {
            self.request_frame(win);
        }
    }

    /// A click on one of them.
    pub(crate) fn click_tray_icon(&mut self, i: usize, click: Click, at: Option<(i32, i32)>) {
        let Some(id) = self.dock.tray.get(i).map(|t| t.id) else {
            return;
        };
        let long = Duration::from_millis(u64::from(inputprefs::double_click_ms()));
        let click = match (click, self.tray.last.take()) {
            (Click::Left, Some((of, when))) if of == id && when.elapsed() < long => Click::Double,
            (Click::Left, _) => {
                self.tray.last = Some((id, Instant::now()));
                Click::Left
            }
            (other, _) => other,
        };
        if let Some(h) = &self.tray_host {
            h.click(id, click, at);
        }
    }

    /// Made-up icons, for design review.
    pub(crate) fn demo_tray(dock: &mut dock::Dock) {
        for (i, (file, tip)) in [("shell32.dll", "Backup"), ("shell32.dll", "Chat")]
            .into_iter()
            .enumerate()
        {
            let at = if i == 0 { -16826 } else { -16783 };
            dock.tray.push(TrayIcon {
                id: i as u64,
                look: 0,
                tip: tip.into(),
                image: crow_win32::icon::resource(file, at, 32)
                    .and_then(|icon| dock.renderer.image_from_icon(&icon).ok()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_named_by_its_tooltip() {
        assert_eq!(name_of("Steam\nOnline", None), "Steam");
        assert_eq!(name_of("  ", None), "App");
    }
}
