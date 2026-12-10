//! Settings > Desktop: how pictures are placed and the color behind them, a picture for each
//! display, Windows' own icons on the desktop, the colors of other programs' windows, and
//! what windows do when a display goes.

use crow_config::Settings;
use crow_render::Color;
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::monitor::{self, Named};
use crow_win32::ownpage::{self, DesktopIcon, Own};
use crow_win32::wallpaper::{self, Fit, Wallpaper};
use crow_win32::{Win, personalize};

use crate::page::{Form, Group, Note, Row, Source, Typed, Worker, button, choice, primary, spot};

const PLAIN: usize = 1;
const TITLE_BARS: usize = 2;
const SCROLL_BARS: usize = 3;
const MINIMIZE: usize = 4;
const REMEMBER: usize = 5;
const EDGES: usize = 6;
const OURS: usize = 7;
const USE_COLOR: usize = 8;
const MORE: usize = 9;
const FIT: usize = 20;
const BACK: usize = 30;
const ICON: usize = 50;
const ACCENT: usize = 60;
/// Choose a picture for display `i`.
const DISPLAY: usize = 100;
const BOX: usize = 200;

/// Colors of the desktop: Windows' own over the years, and quiet ones.
const COLORS: [(u8, u8, u8); 8] = [
    (0, 0, 0),
    (58, 58, 58),
    (0, 78, 152),
    (58, 110, 165),
    (0, 128, 128),
    (32, 84, 48),
    (84, 32, 84),
    (110, 40, 40),
];
/// Accent colors of Windows'.
const ACCENTS: [(u8, u8, u8); 8] = [
    (0, 120, 212),
    (0, 153, 188),
    (16, 137, 62),
    (247, 99, 12),
    (232, 17, 35),
    (195, 0, 82),
    (116, 77, 169),
    (104, 118, 138),
];

struct Shown {
    display: Named,
    wall: Option<Wallpaper>,
}

pub struct DesktopPage {
    displays: Vec<Shown>,
    form: Form<1>,
    worker: Worker<Note>,
}

fn read() -> Vec<Shown> {
    monitor::named()
        .into_iter()
        .map(|display| Shown {
            wall: wallpaper::for_monitor(display.rects.monitor).ok(),
            display,
        })
        .collect()
}

/// "#2E8BDE" or "2e8bde". (Pure; unit tested.)
fn color(text: &str) -> Option<(u8, u8, u8)> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 || !t.is_ascii() {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&t[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

fn note(r: crow_win32::Result<()>) -> Note {
    let e = r.err()?;
    Some((format!("Not changed: {}", e.message()), true))
}

fn shade((r, g, b): (u8, u8, u8)) -> Color {
    Color::rgba(r, g, b, 1.0)
}

impl DesktopPage {
    pub fn new(win: Option<Win>) -> Self {
        Self {
            displays: read(),
            form: Form::default(),
            worker: Worker::new(win),
        }
    }

    /// Does something with the wallpaper, away from the window's thread.
    fn change(&mut self, f: impl FnOnce() -> crow_win32::Result<()> + Send + 'static) -> Note {
        self.worker.then(move |r| r.send(note(f())));
        None
    }

    fn choose(&mut self, i: usize) -> Note {
        let shown = self.displays.get(i)?;
        let at = shown.display.rects.monitor;
        let now = shown.wall.as_ref().and_then(|w| w.path.clone());
        let picker = Picker {
            what: Pick::File,
            title: "A picture for this display".into(),
            start: now.map(Into::into),
            filters: vec![(
                "Pictures".into(),
                "*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp;*.heic".into(),
            )],
            ..Default::default()
        };
        self.worker.then(move |r| {
            let chosen = filesapp::pick(&picker).unwrap_or_default();
            if let Some(p) = chosen.first() {
                r.send(note(wallpaper::set_on(at, &p.to_string_lossy())));
            }
        });
        None
    }

    fn pictures(&self) -> Group {
        let now = self.displays.iter().find_map(|d| d.wall.as_ref());
        let fits = Fit::ALL
            .iter()
            .enumerate()
            .map(|(i, (f, label))| choice(*label, now.is_some_and(|w| w.fit == *f), FIT + i))
            .collect();
        let mut rows =
            vec![Row::new('\u{E740}', "Fit", "How pictures are placed on the desktop").with(fits)];
        let many = self.displays.len() > 1;
        for (i, d) in self.displays.iter().enumerate() {
            let r = d.display.rects.monitor;
            let title = match many {
                true => format!("Picture of display {}", i + 1),
                false => "Picture".into(),
            };
            let name = match &d.wall {
                Some(w) => match w.path.as_deref() {
                    Some(p) => p.rsplit('\\').next().unwrap_or(p).to_string(),
                    None => "None: the color alone".into(),
                },
                None => "Windows doesn't say".into(),
            };
            let sub = match many {
                true => format!("{name} \u{B7} {} \u{D7} {}", r.width(), r.height()),
                false => name,
            };
            rows.push(
                Row::new('\u{E7F4}', title, sub).with(vec![button("Choose\u{2026}", DISPLAY + i)]),
            );
        }
        let back = now.map(|w| w.background);
        let mut buttons: Vec<_> = COLORS
            .iter()
            .enumerate()
            .map(|(i, c)| spot(shade(*c), back == Some(*c), BACK + i))
            .collect();
        buttons.push(button("Only the color", PLAIN));
        rows.push(Row::new('\u{E790}', "Color", "Behind and around pictures").with(buttons));
        let mut own = Row::new(
            '\u{E790}',
            "Another color",
            "Red, green and blue as six digits",
        )
        .field(self.form.field(0, "#2E8BDE", BOX, 130.0));
        if !self.form.get(0).is_empty() {
            own = own.with(vec![primary("Use", USE_COLOR)]);
        }
        rows.push(own);
        rows.push(
            Row::new(
                '\u{E771}',
                "Wallpapers, and changing them by themselves",
                match Settings::load().wallpaper_rotate {
                    true => "They change by themselves now: all displays get the same one",
                    false => "Folders of pictures, how often, light and dark",
                },
            )
            .with(vec![button("Personalization", MORE)]),
        );
        Group::new("Wallpaper", rows)
    }

    fn icons(&self) -> Group {
        let rows = DesktopIcon::ALL
            .iter()
            .enumerate()
            .map(|(i, (icon, name))| {
                let (glyph, sub) = match icon {
                    DesktopIcon::ThisPc => ('\u{E7F8}', "Drives and folders"),
                    DesktopIcon::Files => ('\u{E8B7}', "Your own folder, with all the others"),
                    DesktopIcon::Network => ('\u{E968}', "The other PCs"),
                    DesktopIcon::RecycleBin => ('\u{E74D}', "What was deleted"),
                    DesktopIcon::ControlPanel => ('\u{E713}', "Opens Settings"),
                };
                Row::new(glyph, *name, sub).switched(icon.shown(), ICON + i)
            })
            .collect();
        Group::new("Icons on the desktop", rows)
    }

    fn windows(&self) -> Group {
        let accent = personalize::windows_accent();
        let mut spots: Vec<_> = ACCENTS
            .iter()
            .enumerate()
            .map(|(i, c)| spot(shade(*c), accent == Some(*c), ACCENT + i))
            .collect();
        if Settings::load().accent.is_some() {
            spots.push(button("CrowShell's", OURS));
        }
        Group::new(
            "Windows of other programs",
            vec![
                Row::new(
                    '\u{E790}',
                    "Their accent color",
                    "All of them follow after the next sign-in",
                )
                .with(spots),
                Row::new(
                    '\u{E737}',
                    "Accent color on title bars and borders",
                    "Of the window in front, where a program doesn't draw its own",
                )
                .switched(ownpage::TITLE_BARS.on(), TITLE_BARS),
                Row::new(
                    '\u{E74B}',
                    "Always show scroll bars",
                    "Apps from the Store hide them otherwise",
                )
                .switched(!ownpage::THIN_SCROLLBARS.on(), SCROLL_BARS),
            ],
        )
    }

    fn gone(&self) -> Group {
        Group::new(
            "When a display comes and goes",
            vec![
                Row::new(
                    '\u{E8A0}',
                    "Minimize its windows when it goes",
                    "Off: they come to another display",
                )
                .switched(!ownpage::DISPLAY_GONE.on(), MINIMIZE),
                Row::new(
                    '\u{E81C}',
                    "Windows go back when it comes again",
                    "To where they were on it",
                )
                .switched(!ownpage::DISPLAY_BACK.on(), REMEMBER),
                Row::new(
                    '\u{E962}',
                    "The pointer passes the corners",
                    "Between displays of different sizes it isn't stopped",
                )
                .switched(ownpage::POINTER_EDGES.on(), EDGES),
            ],
        )
        .about("Windows looks at these when you sign in.")
    }
}

impl Source for DesktopPage {
    fn refresh(&mut self) {
        self.displays = read();
    }

    fn woke(&mut self) -> Note {
        let all = self.worker.take();
        self.displays = read();
        all.into_iter().flatten().next()
    }

    fn groups(&mut self) -> Vec<Group> {
        vec![self.pictures(), self.icons(), self.windows(), self.gone()]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        self.form.focus = (id == BOX).then_some(0);
        let flip = |o: Own| note(o.flip());
        match id {
            PLAIN => self.change(wallpaper::set_plain),
            TITLE_BARS => note(ownpage::set_title_bars(!ownpage::TITLE_BARS.on())),
            SCROLL_BARS => flip(ownpage::THIN_SCROLLBARS),
            MINIMIZE => flip(ownpage::DISPLAY_GONE),
            REMEMBER => flip(ownpage::DISPLAY_BACK),
            EDGES => flip(ownpage::POINTER_EDGES),
            OURS => note(personalize::set_windows_accent(Settings::load().accent?)),
            USE_COLOR => self.use_color(),
            MORE => {
                crate::go(win, crate::SEC_PERSONAL);
                None
            }
            FIT..BACK => {
                let fit = Fit::ALL.get(id - FIT)?.0;
                self.change(move || wallpaper::set_fit(fit))
            }
            BACK..ICON => {
                let c = *COLORS.get(id - BACK)?;
                self.change(move || wallpaper::set_background(c))
            }
            ICON..ACCENT => {
                let icon = DesktopIcon::ALL.get(id - ICON)?.0;
                let r = icon.show(!icon.shown());
                crate::tell_dock(); // and CrowShell's desktop
                note(r)
            }
            ACCENT..DISPLAY => note(personalize::set_windows_accent(*ACCENTS.get(id - ACCENT)?)),
            DISPLAY..BOX => self.choose(id - DISPLAY),
            _ => None,
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match self.form.typed(c) {
            Typed::Nothing => None,
            Typed::Done => Some(self.use_color()),
            Typed::Changed | Typed::Left => Some(None),
        }
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }
}

impl DesktopPage {
    fn use_color(&mut self) -> Note {
        let Some(c) = color(self.form.get(0)) else {
            return Some(("A color is six digits: #2E8BDE".into(), true));
        };
        self.form.clear();
        self.change(move || wallpaper::set_background(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_colors() {
        assert_eq!(color("#2E8BDE"), Some((0x2E, 0x8B, 0xDE)));
        assert_eq!(color(" 008080 "), Some((0, 128, 128)));
        for bad in ["", "#fff", "12345g", "1234567", "äöü"] {
            assert_eq!(color(bad), None, "{bad}");
        }
        assert!(COLORS.len() <= ICON - BACK && ACCENTS.len() <= DISPLAY - ACCENT);
    }
}
