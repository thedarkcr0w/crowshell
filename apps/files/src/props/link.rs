//! The Shortcut page: what it opens and how, and its picture.

use std::path::{Path, PathBuf};

use crow_render::{Image, Rect};
use crow_theme::window::CARD_HOVER;
use crow_theme::{FAINT, MUTED};
use crow_ui::field::Field;
use crow_ui::kit::{self, Cx, Kind as Look, Ui, VK_DELETE, button};
use crow_win32::msg::{VK_BACK, VK_ESCAPE, VK_RETURN, VK_TAB};
use crow_win32::shortcut::{self, Shortcut, Show};

use super::{Id as Place, LABEL_W, M, Props, failed, held};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Target,
    Args,
    Dir,
    Key,
    Comment,
    Run(Show),
    Admin,
    /// Opens the target's folder.
    Find,
    ChangeIcon,
    IconFile,
    /// Reads the pictures in the file typed.
    Look,
    Icon(usize),
}

impl Id {
    const FIELDS: [Id; 5] = [Id::Target, Id::Args, Id::Dir, Id::Key, Id::Comment];
}

/// Where Windows keeps most of its pictures.
const PICTURES: &str = r"%SystemRoot%\System32\imageres.dll";
const MAX_ICONS: u32 = 400;
const CELL: f32 = 46.0;

pub struct Link {
    pub path: PathBuf,
    old: Shortcut,
    new: Shortcut,
    target: Field,
    args: Field,
    dir: Field,
    key: Field,
    comment: Field,
    /// The file pictures are picked from, while one is picked.
    icon_file: Option<Field>,
    icons: Vec<Image>,
}

impl Link {
    pub fn read(path: &Path) -> crow_win32::Result<Self> {
        let s = shortcut::read(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            target: Field::with(&s.target),
            args: Field::with(&s.args),
            dir: Field::with(&s.dir),
            key: Field::with(&shortcut::hotkey_text(s.hotkey)),
            comment: Field::with(&s.comment),
            icon_file: None,
            icons: Vec::new(),
            new: s.clone(),
            old: s,
        })
    }

    /// The fields shown, in their order.
    pub fn fields(&self) -> &'static [Id] {
        match self.icon_file {
            Some(_) => &[Id::IconFile],
            None => &Id::FIELDS,
        }
    }

    pub fn field(&mut self, id: Id) -> Option<&mut Field> {
        Some(match id {
            Id::Target => &mut self.target,
            Id::Args => &mut self.args,
            Id::Dir => &mut self.dir,
            Id::Comment => &mut self.comment,
            Id::IconFile => self.icon_file.as_mut()?,
            _ => return None,
        })
    }

    /// What the shortcut is to be.
    fn wanted(&self) -> Shortcut {
        let t = |f: &Field| f.text.trim().to_string();
        Shortcut {
            target: t(&self.target).trim_matches('"').to_string(),
            args: t(&self.args),
            dir: t(&self.dir).trim_matches('"').to_string(),
            comment: t(&self.comment),
            ..self.new.clone()
        }
    }

    pub fn dirty(&self) -> bool {
        self.wanted() != self.old
    }

    pub fn save(&mut self) -> Result<(), String> {
        let new = self.wanted();
        let target = crow_win32::startup::expand_env(&new.target);
        if new.target != self.old.target && !Path::new(&target).exists() {
            return Err(format!("There is no \u{201C}{}\u{201D}", new.target));
        }
        shortcut::write(&self.path, &new).map_err(|e| failed("Can't change the shortcut", &e))?;
        self.old = new;
        Ok(())
    }

    /// Reads the pictures in the file typed.
    fn look(&mut self, cx: &Cx<'_>) {
        let Some(f) = &self.icon_file else { return };
        let icons = shortcut::icons_in(f.text.trim(), cx.px(32.0), MAX_ICONS);
        let all = icons.iter().filter_map(|i| cx.r.image_from_icon(i).ok());
        self.icons = all.collect();
    }
}

impl Props {
    pub(super) fn draw_link(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let x = M + LABEL_W;
        let focus = self.focus;
        let Some(l) = &mut self.link else { return top };
        let mut y = top;
        if l.icon_file.is_some() {
            return l.draw_icons(ui, top, focus);
        }
        let place = Place::Link;
        let of_app = l.old.target.is_empty();
        for id in [Id::Target, Id::Args, Id::Dir, Id::Key] {
            let (label, hint) = match id {
                Id::Target if of_app => ("Opens", "An app or a folder of Windows"),
                Id::Target => ("Opens", ""),
                Id::Args => ("Arguments", "None"),
                Id::Dir => ("Starts in", "The folder of the program"),
                _ => ("Shortcut key", "None: press the keys"),
            };
            let at = Rect::new(M, y, LABEL_W, 30.0);
            ui.text(label, &ui.st.body, at, MUTED);
            let mut r = Rect::new(x, y, right - x, 30.0);
            if id == Id::Target && !of_app {
                let b = button(Some('\u{E838}'), "", place(Id::Find), Look::Quiet);
                ui.button(Rect::new(right - 30.0, y, 30.0, 30.0), &b);
                r.w -= 34.0;
            }
            let focused = focus == Some(place(id));
            let f = if id == Id::Key {
                Some(&mut l.key)
            } else {
                l.field(id)
            };
            if let Some(f) = f {
                f.draw(ui, r, place(id), focused, None, hint);
            }
            y += 38.0;
        }
        let at = Rect::new(x, y - 6.0, right - x, 20.0);
        ui.text(
            "Keys work while Windows' own desktop runs.",
            &ui.st.small,
            at,
            FAINT,
        );
        y += 24.0;

        ui.text("Window", &ui.st.body, Rect::new(M, y, LABEL_W, 30.0), MUTED);
        let shows = [
            (Show::Normal, "Normal"),
            (Show::Minimized, "Minimized"),
            (Show::Maximized, "Maximized"),
        ];
        let buttons = shows.map(|(s, t)| {
            let look = if l.new.show == s {
                Look::On
            } else {
                Look::Normal
            };
            button(None, t, place(Id::Run(s)), look)
        });
        ui.buttons_left(x, y, 30.0, &buttons);
        y += 40.0;

        ui.text(
            "Comment",
            &ui.st.body,
            Rect::new(M, y, LABEL_W, 30.0),
            MUTED,
        );
        let r = Rect::new(x, y, right - x, 30.0);
        let focused = focus == Some(place(Id::Comment));
        l.comment.draw(ui, r, place(Id::Comment), focused, None, "");
        y += 44.0;

        let on = Some(l.new.admin);
        ui.check(x, y, "Run as administrator", on, !of_app, place(Id::Admin));
        y += 40.0;
        let b = button(
            Some('\u{E8B9}'),
            "Change the picture…",
            place(Id::ChangeIcon),
            Look::Normal,
        );
        ui.buttons_left(x, y, 30.0, &[b]);
        y + 36.0
    }

    /// A key while the shortcut key has the focus: whether it was for it.
    pub(super) fn key_link(&mut self, vk: u16) -> bool {
        if [VK_ESCAPE.0, VK_RETURN.0, VK_TAB.0].contains(&vk) {
            return false;
        }
        let Some(l) = &mut self.link else {
            return false;
        };
        let (shift, ctrl, alt) = held();
        if vk == VK_BACK.0 || (vk == VK_DELETE && !ctrl && !alt) {
            l.new.hotkey = 0;
        } else if let Some(k) = shortcut::hotkey_of(vk, ctrl, shift, alt) {
            l.new.hotkey = k;
        }
        l.key.set(&shortcut::hotkey_text(l.new.hotkey));
        true
    }

    pub(super) fn click_link(&mut self, id: Id, cx: &Cx<'_>) {
        let Some(l) = &mut self.link else { return };
        match id {
            Id::Run(s) => l.new.show = s,
            Id::Admin => l.new.admin = !l.new.admin,
            Id::Find => {
                let target = crow_win32::startup::expand_env(l.target.text.trim());
                let target = PathBuf::from(target);
                let dir = target.parent().unwrap_or(&target).to_path_buf();
                if let Err(e) = crate::reveal_in_files(&dir, &target) {
                    self.note = Some((e, true));
                }
            }
            Id::ChangeIcon => {
                let has = |f: &str| !f.is_empty() && !shortcut::icons_in(f, 16, 2).is_empty();
                let file = [l.new.icon.0.clone(), l.target.text.clone()]
                    .into_iter()
                    .find(|f| has(f))
                    .unwrap_or_else(|| PICTURES.into());
                l.icon_file = Some(Field::with(&file));
                l.look(cx);
                self.scroll = 0.0;
            }
            Id::Look => {
                l.look(cx);
                if l.icons.is_empty() {
                    if let Some(f) = &mut l.icon_file {
                        f.set(PICTURES);
                    }
                    l.look(cx);
                }
            }
            Id::Icon(i) => {
                if let Some(f) = l.icon_file.take() {
                    l.new.icon = (f.text.trim().to_string(), i as i32);
                    let icon = std::mem::take(&mut l.icons);
                    self.icon = icon.into_iter().nth(i);
                }
                self.scroll = 0.0;
            }
            _ => {}
        }
    }
}

impl Link {
    /// The pictures to choose from.
    fn draw_icons(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32, focus: Option<Place>) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let b = button(None, "Show", Place::Link(Id::Look), Look::Normal);
        let bw = ui.button_w(&b);
        let Some(file) = &mut self.icon_file else {
            return top;
        };
        let at = Rect::new(M, top, right - M - bw - 8.0, 30.0);
        let id = Place::Link(Id::IconFile);
        file.draw(
            ui,
            at,
            id,
            focus == Some(id),
            None,
            "A program or a file with pictures",
        );
        ui.button(Rect::new(right - bw, top, bw, 30.0), &b);
        let y = top + 42.0;
        if self.icons.is_empty() {
            let at = Rect::new(M, y, right - M, 30.0);
            ui.text("There are no pictures in it.", &ui.st.body, at, MUTED);
            return y + 30.0;
        }
        let cols = (((right - M) / CELL) as usize).max(1);
        for (i, img) in self.icons.iter().enumerate() {
            let r = Rect::new(
                M + (i % cols) as f32 * CELL,
                y + (i / cols) as f32 * CELL,
                CELL - 2.0,
                CELL - 2.0,
            );
            let id = Place::Link(Id::Icon(i));
            if ui.hot(id) {
                ui.c.fill_round_rect(r, 8.0, CARD_HOVER);
            }
            kit::fit(ui.c, img, r.inset(6.0, 6.0));
            ui.hit(r, id);
        }
        y + self.icons.len().div_ceil(cols) as f32 * CELL
    }
}
