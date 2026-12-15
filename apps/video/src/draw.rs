//! How Video looks: Lucent, as Player and Photos: the title bar of its own, dark around the
//! picture, the controls over its bottom with a soft shade, panels at the right (the list,
//! what is known of the film, colors and sound), and "Open a file" with the files of late
//! when nothing plays.

use crow_render::{Color, Rect};
use crow_theme::window::{BORDER, CARD, SELECTED};
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::{Id, Kind, Ui};
use crow_win32::dpi;

use super::*;

/// The parts drawn over the picture, each a layer of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Bottom,
    Top,
}

const ROW_H: f32 = 34.0;

impl Video {
    pub(crate) fn draw_all(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let full = self.full.is_some();
        let top = if full { 0.0 } else { TITLE_H };
        let panel_w = match self.panel {
            Panel::None => 0.0,
            _ => PANEL_W.min(w * 0.45),
        };
        let pic = Rect::new(0.0, top, (w - panel_w).max(0.0), (h - top).max(0.0));
        self.picture = pic;
        if !full {
            ui.text("Video", &st.heading, Rect::new(18.0, 4.0, 80.0, 36.0), TEXT);
            if let Some(url) = self
                .list
                .current()
                .filter(|_| self.engine.is_some() || self.still.is_some())
            {
                let room = (w - crow_ui::caption::WIDTH - 90.0 - 24.0).max(0.0);
                ui.text(
                    &playlist::name(url),
                    &st.body,
                    Rect::new(90.0, 6.0, room, 32.0),
                    MUTED,
                );
            }
        }
        // Dark around the picture; the window's own glass where nothing plays.
        let film = self.engine.is_some() || self.still.is_some();
        if film {
            ui.c.fill_rect(pic, Color::rgba(0, 0, 0, 1.0));
        }
        ui.hit(pic, PICTURE);
        let live = self.live();
        if let Some(win) = self.win {
            let d = win.dpi();
            let px = |v: f32| dpi::to_px(v, d);
            let at = (live && pic.w >= 2.0 && pic.h >= 2.0)
                .then(|| (px(pic.x), px(pic.y), px(pic.right()), px(pic.bottom())));
            if let Some(s) = &mut self.screen {
                s.place(at);
            }
        }
        if !live {
            match (&self.still, film) {
                (Some(_), _) => self.draw_still(ui, pic),
                (None, true) => self.draw_sound_only(ui, pic),
                (None, false) => self.draw_empty(ui, pic),
            }
        }
        if film && self.error.is_none() {
            self.draw_part(ui, Part::Bottom);
            self.draw_part(ui, Part::Top);
        }
        if panel_w > 0.0 {
            let r = Rect::new(pic.right(), top, panel_w, h - top);
            self.draw_panel(ui, r);
        }
        if let Some(e) = self.error.clone() {
            self.draw_error(ui, pic, &e);
        }
        if self.url.is_some() {
            self.draw_url(ui, (w, h));
        }
    }

    /// The picture of a snapshot, with its subtitles.
    fn draw_still(&mut self, ui: &mut Ui<'_, '_>, pic: Rect) {
        let Some((img, at)) = &self.still else { return };
        let (iw, ih) = img.size();
        let src = Source {
            width: iw,
            height: ih,
            sar: None,
            turn: 0,
        };
        let (d, ..) = layout::fit((pic.w, pic.h), &src, &self.view);
        let r = Rect::new(pic.x + d[0], pic.y + d[1], d[2], d[3]);
        ui.clip(pic, |ui| ui.c.image(img, r, 1.0));
        let at = *at;
        if self.sub_choice == SubChoice::Off {
            return;
        }
        let Some(fit) = self.source() else { return };
        let (dest, ..) = layout::fit((pic.w, pic.h), &fit, &self.view);
        let lift = if self.controls_seen() { BAR_H } else { 0.0 };
        let (delay, size) = (self.sub_delay, self.settings.subtitle_size);
        let layers = self
            .subs
            .layers(ui.r, at, delay, size, dest, (pic.w, pic.h), lift);
        for t in layers {
            if t.from > at || at >= t.to {
                continue;
            }
            let l = &t.layer;
            if let Ok(img) = ui.r.image_from_pixels(&l.pixels, 96.0) {
                let r = Rect::new(pic.x + l.at[0], pic.y + l.at[1], l.at[2], l.at[3]);
                ui.c.image(&img, r, l.opacity);
            }
        }
    }

    /// A file of sound only: its name, big.
    fn draw_sound_only(&mut self, ui: &mut Ui<'_, '_>, pic: Rect) {
        let st = ui.st;
        let cy = pic.y + pic.h * 0.4;
        let r = Rect::new(pic.x, cy - 60.0, pic.w, 60.0);
        ui.text("\u{E8D6}", &st.glyph_big, r, FAINT);
        let name = self.list.current().map(playlist::name).unwrap_or_default();
        let r = Rect::new(pic.x + 24.0, cy + 6.0, pic.w - 48.0, 40.0);
        let looks = &self.looks;
        ui.text(&name, &looks.big, r, TEXT);
    }

    /// Nothing plays: "Open a file", and what was opened lately.
    fn draw_empty(&mut self, ui: &mut Ui<'_, '_>, pic: Rect) {
        let st = ui.st;
        let cw = 520.0f32.min(pic.w - 32.0);
        let x = pic.x + (pic.w - cw) / 2.0;
        let recent = self.recent.len().min(6);
        let tall = 220.0
            + if recent > 0 {
                44.0 + recent as f32 * ROW_H
            } else {
                0.0
            };
        let mut y = pic.y + ((pic.h - tall) * 0.42).max(16.0);
        let icon = Rect::new(x, y, cw, 52.0);
        let big =
            ui.r.text_style(crow_theme::FONT_ICONS, 44.0, WEIGHT_NORMAL, Align::Center);
        if let Ok(s) = big {
            ui.text("\u{E714}", &s, icon, ACCENT);
        }
        y += 62.0;
        ui.text(
            "Open a file",
            &self.looks.big,
            Rect::new(x, y, cw, 42.0),
            TEXT,
        );
        y += 44.0;
        ui.text(
            "or drop films and folders here",
            &st.body_c,
            Rect::new(x, y, cw, 22.0),
            MUTED,
        );
        y += 40.0;
        let buttons: [(&str, Id, Kind); 3] = [
            ("Open files", OPEN_FILE, Kind::Primary),
            ("Open a folder", OPEN_FOLDER, Kind::Normal),
            ("Network stream", OPEN_URL, Kind::Normal),
        ];
        let widths: Vec<f32> = buttons
            .iter()
            .map(|b| ui.button_w(b.0).max(110.0))
            .collect();
        let all: f32 = widths.iter().sum::<f32>() + 10.0 * 2.0;
        let mut bx = x + (cw - all) / 2.0;
        for ((label, id, kind), bw) in buttons.iter().zip(widths) {
            ui.button(Rect::new(bx, y, bw, 34.0), label, *id, *kind);
            bx += bw + 10.0;
        }
        y += 34.0 + 32.0;
        if recent == 0 {
            return;
        }
        ui.text(
            "Opened lately",
            &st.strong,
            Rect::new(x, y, cw, 22.0),
            MUTED,
        );
        y += 30.0;
        for i in 0..recent {
            let f = self.recent[i].clone();
            let r = Rect::new(x - 8.0, y, cw + 16.0, ROW_H - 2.0);
            let id = (RECENT, i);
            ui.plate(r, 8.0, id, Kind::Flat(false));
            let glyph = if playlist::is_url(&f) {
                '\u{E774}'
            } else {
                '\u{E8A5}'
            };
            ui.glyph(glyph, &st.glyph, Rect::new(x, y, 24.0, ROW_H - 2.0), MUTED);
            let name = playlist::name(&f);
            let nw = (ui.width(&name, &st.body) + 12.0).min(cw * 0.6);
            ui.text(
                &name,
                &st.body,
                Rect::new(x + 32.0, y + 6.0, nw, 20.0),
                TEXT,
            );
            let place = Path::new(&f)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !playlist::is_url(&f) {
                let pr = Rect::new(x + 32.0 + nw, y + 7.0, cw - 32.0 - nw, 20.0);
                ui.text(&place, &st.small_r, pr, FAINT);
            }
            y += ROW_H;
        }
    }

    fn draw_error(&mut self, ui: &mut Ui<'_, '_>, pic: Rect, e: &str) {
        let st = ui.st;
        let cw = 460.0f32.min(pic.w - 32.0);
        let bh = ui.r.measure_height(&app::utf16(e), &st.wrap, cw - 48.0);
        let ch = 24.0 + 30.0 + bh + 24.0 + 34.0 + 20.0;
        let r = Rect::new(
            pic.x + (pic.w - cw) / 2.0,
            pic.y + ((pic.h - ch) * 0.42).max(8.0),
            cw,
            ch,
        );
        ui.c.shadow(r, 14.0, 10.0, 32.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 14.0, Color::rgba(38, 38, 44, 1.0));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 13.5, BORDER, 1.0);
        let x = r.x + 24.0;
        ui.glyph(
            '\u{E7BA}',
            &st.glyph,
            Rect::new(x, r.y + 20.0, 20.0, 24.0),
            AMBER,
        );
        ui.text(
            "This can't be played",
            &st.heading,
            Rect::new(x + 28.0, r.y + 18.0, cw - 76.0, 28.0),
            TEXT,
        );
        ui.text(
            e,
            &st.wrap,
            Rect::new(x, r.y + 54.0, cw - 48.0, bh + 4.0),
            MUTED,
        );
        let bw = 96.0;
        let b = Rect::new(r.right() - 20.0 - bw, r.bottom() - 54.0, bw, 34.0);
        ui.button(b, "OK", ERROR_OK, Kind::Primary);
    }

    fn draw_url(&mut self, ui: &mut Ui<'_, '_>, (w, h): (f32, f32)) {
        let st = ui.st;
        ui.c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0, 0, 0, 0.45));
        ui.hit(Rect::new(0.0, 0.0, w, h), app::SCRIM);
        let cw = 520.0f32.min(w - 32.0);
        let ch = 190.0;
        let r = Rect::new((w - cw) / 2.0, ((h - ch) * 0.4).max(8.0), cw, ch);
        ui.c.shadow(r, 14.0, 10.0, 32.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 14.0, Color::rgba(38, 38, 44, 1.0));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 13.5, BORDER, 1.0);
        let x = r.x + 24.0;
        ui.text(
            "Open a network stream",
            &st.heading,
            Rect::new(x, r.y + 18.0, cw - 48.0, 28.0),
            TEXT,
        );
        ui.text(
            "An address: http, https, rtsp, rtmp, or a playlist (HLS, .m3u8).",
            &st.small,
            Rect::new(x, r.y + 50.0, cw - 48.0, 20.0),
            MUTED,
        );
        let f = Rect::new(x, r.y + 80.0, cw - 48.0, 34.0);
        if let Some(field) = &mut self.url {
            field.draw(ui, f, URL_FIELD, true, "https://");
        }
        let mut right = r.right() - 20.0;
        for (label, id, kind) in [
            ("Play", URL_PLAY, Kind::Primary),
            ("Cancel", URL_CANCEL, Kind::Normal),
        ] {
            let bw = ui.button_w(label).max(90.0);
            ui.button(
                Rect::new(right - bw, r.bottom() - 54.0, bw, 34.0),
                label,
                id,
                kind,
            );
            right -= bw + 8.0;
        }
    }

    /// Over the picture: the controls at its bottom, or the words at its top.
    pub(crate) fn draw_part(&mut self, ui: &mut Ui<'_, '_>, part: Part) {
        let Some(area) = self.part_area(part) else {
            if part == Part::Bottom {
                self.seek_r = Rect::default();
            }
            return;
        };
        match part {
            Part::Bottom => self.draw_controls(ui, area),
            Part::Top => self.draw_top(ui, area),
        }
    }

    fn draw_top(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let full = self.full.is_some() && self.controls_seen();
        if full {
            ui.c.fill_round_rect_vgradient(
                area,
                0.0,
                Color::rgba(0, 0, 0, 0.6),
                Color::rgba(0, 0, 0, 0.0),
            );
        }
        let x = area.x + 24.0;
        let mut y = area.y + 18.0;
        let shadowed = |ui: &mut Ui<'_, '_>, s: &str, style: &TextStyle, r: Rect, c: Color| {
            ui.text(s, style, r.offset(0.0, 1.5), Color::rgba(0, 0, 0, 0.7));
            ui.text(s, style, r, c);
        };
        let w = (area.w - 48.0).max(0.0);
        if let Some(o) = self.osd.clone() {
            shadowed(ui, &o, &self.looks.osd, Rect::new(x, y, w, 30.0), TEXT);
            y += 36.0;
        } else if full && let Some(url) = self.list.current() {
            let name = playlist::name(url);
            shadowed(ui, &name, &st.heading, Rect::new(x, y, w * 0.7, 26.0), TEXT);
            y += 32.0;
        }
        if full {
            // The time of day, as in a full screen film on Windows' own players.
            let now = String::from_utf16_lossy(&crow_win32::clock::now().time_short());
            let r = Rect::new(area.right() - 124.0, area.y + 18.0, 100.0, 26.0);
            shadowed(ui, &now, &st.body_r, r, MUTED);
        }
        if let Some(at) = self.resume {
            let label = format!("Continue from {}", info::clock(at));
            let bw = ui.button_w(&label).max(150.0);
            let r = Rect::new(x, y, bw + 42.0, 40.0);
            ui.c.fill_round_rect(r, 10.0, Color::rgba(32, 32, 38, 0.92));
            ui.c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, BORDER, 1.0);
            ui.button(
                Rect::new(r.x + 3.0, r.y + 3.0, bw, 34.0),
                &label,
                RESUME,
                Kind::Primary,
            );
            ui.icon(
                Rect::new(r.right() - 37.0, r.y + 4.0, 34.0, 32.0),
                '\u{E711}',
                RESUME_NO,
                Kind::Flat(false),
            );
        }
    }

    fn draw_controls(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let bar = Rect::new(area.x, area.bottom() - BAR_H, area.w, BAR_H);
        let shade = Rect::new(area.x, bar.y - 64.0, area.w, area.bottom() - bar.y + 64.0);
        ui.c.fill_round_rect_vgradient(
            shade,
            0.0,
            Color::rgba(0, 0, 0, 0.0),
            Color::rgba(0, 0, 0, 0.78),
        );
        let (at, long) = self.time();
        let at = match (self.drag, self.hover_seek) {
            (Some(Drag::Seek), Some(p)) => f64::from(p) * long,
            _ => at,
        };
        // The time, and the seek bar between.
        let line = bar.y + 14.0;
        let left = Rect::new(bar.x + 16.0, line, 70.0, 18.0);
        ui.text(&info::clock(at), &self.looks.time, left, TEXT);
        let right = Rect::new(bar.right() - 86.0, line, 70.0, 18.0);
        let end = match (self.settings.remaining, long > 0.0) {
            (true, true) => format!("\u{2212}{}", info::clock(long - at)),
            (false, true) => info::clock(long),
            _ => "Live".into(),
        };
        ui.text(&end, &self.looks.time_r, right, TEXT);
        ui.hit(right, TIME);
        let seek = Rect::new(bar.x + 92.0, line - 2.0, (bar.w - 184.0).max(10.0), 22.0);
        self.draw_seek(ui, seek, at, long);

        // The buttons.
        let mid = bar.y + 68.0;
        let round = |x: f32, k: f32| Rect::new(x - k, mid - k, 2.0 * k, 2.0 * k);
        let mut x = bar.x + 32.0;
        let some = self.list.items.len() > 1;
        let prev_k = if some { Kind::Flat(false) } else { Kind::Off };
        let r = round(x, 18.0);
        let c = ui.plate(r, 18.0, PREV, prev_k);
        ui.glyph('\u{F8AC}', &st.glyph, r, c);
        x += 50.0;
        self.draw_play(ui, x, mid, 24.0);
        x += 50.0;
        let r = round(x, 18.0);
        let c = ui.plate(r, 18.0, NEXT, prev_k);
        ui.glyph('\u{F8AD}', &st.glyph, r, c);
        x += 40.0;
        let r = round(x, 18.0);
        let c = ui.plate(r, 18.0, STOP, Kind::Flat(false));
        ui.glyph('\u{E71A}', &st.glyph, r, c);
        let begin = x + 30.0;

        // From the right.
        let mut rx = bar.right() - 16.0;
        let full = self.full.is_some();
        let icon = |ui: &mut Ui<'_, '_>, glyph: char, id: Id, on: bool, rx: &mut f32| {
            *rx -= 36.0;
            if *rx < begin {
                return;
            }
            ui.icon(
                Rect::new(*rx, mid - 16.0, 34.0, 32.0),
                glyph,
                id,
                Kind::Flat(on),
            );
        };
        icon(ui, '\u{E712}', MORE, false, &mut rx);
        icon(
            ui,
            if full { '\u{E73F}' } else { '\u{E740}' },
            FULL,
            full,
            &mut rx,
        );
        icon(ui, '\u{E8FD}', LIST, self.panel == Panel::List, &mut rx);
        // The volume, to 200 %.
        let vw = 110.0;
        rx -= vw + 10.0;
        if rx > begin {
            let v = Rect::new(rx, mid - 8.0, vw, 16.0);
            self.volume_r = v;
            let vol = if self.settings.muted {
                0.0
            } else {
                self.settings.volume / 2.0
            };
            ui.c.fill_round_rect(Rect::new(v.x, mid - 2.0, v.w, 4.0), 2.0, white(0.22));
            let part = (v.w * vol).max(4.0);
            let fill = if self.settings.volume > 1.0 {
                AMBER
            } else {
                ACCENT
            };
            ui.c.fill_round_rect(Rect::new(v.x, mid - 2.0, part, 4.0), 2.0, fill);
            ui.c.fill_rect(
                Rect::new(v.x + v.w / 2.0 - 0.5, mid - 5.0, 1.0, 10.0),
                white(0.45),
            );
            let k = if ui.hot(VOLUME) { 7.0 } else { 5.5 };
            ui.c.fill_ellipse(v.x + v.w * vol, mid, k, k, TEXT);
            ui.hit(Rect::new(v.x - 8.0, v.y - 8.0, v.w + 16.0, 32.0), VOLUME);
        }
        let v = self.settings.volume;
        let glyph = match (self.settings.muted, v) {
            (true, _) | (_, 0.0) => '\u{E74F}',
            (_, v) if v < 0.34 => '\u{E993}',
            (_, v) if v < 0.67 => '\u{E994}',
            _ => '\u{E767}',
        };
        icon(ui, glyph, MUTE, self.settings.muted, &mut rx);
        icon(ui, '\u{E8D6}', AUDIO, false, &mut rx);
        icon(
            ui,
            '\u{E7F0}',
            SUBS,
            self.sub_choice != SubChoice::Off,
            &mut rx,
        );
        let label = format!("{}\u{D7}", trim(self.speed));
        let sw = 52.0;
        if rx - sw - 6.0 > begin {
            let r = Rect::new(rx - sw - 4.0, mid - 15.0, sw, 30.0);
            ui.plate(r, 8.0, SPEED, Kind::Flat(false));
            let color = if (self.speed - 1.0).abs() > 1e-6 {
                ACCENT
            } else {
                MUTED
            };
            ui.text(&label, &st.small_c, r, color);
            rx = r.x;
        }
        // What plays, between.
        if let Some(url) = self.list.current()
            && rx - begin > 80.0
        {
            let name = playlist::name(url);
            ui.text(
                &name,
                &st.body,
                Rect::new(begin + 8.0, mid - 10.0, rx - begin - 16.0, 20.0),
                MUTED,
            );
        }
        self.draw_preview(ui, seek, long);
    }

    fn draw_seek(&mut self, ui: &mut Ui<'_, '_>, r: Rect, at: f64, long: f64) {
        self.seek_r = r;
        let part = if long > 0.0 {
            (at / long).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let hot = long > 0.0 && (ui.hot(SEEK) || self.drag == Some(Drag::Seek));
        let h = if hot { 6.0 } else { 4.0 };
        let line = Rect::new(r.x, r.y + (r.h - h) / 2.0, r.w, h);
        ui.c.fill_round_rect(line, h / 2.0, white(0.22));
        if long > 0.0 {
            let buffered = self
                .engine
                .as_ref()
                .map_or(0.0, |e| (e.shared.buffered() / long).clamp(0.0, 1.0) as f32);
            if buffered > part {
                let b = Rect::new(line.x, line.y, line.w * buffered, h);
                ui.c.fill_round_rect(b, h / 2.0, white(0.34));
            }
        }
        if part > 0.0 {
            let w = (line.w * part).max(h);
            ui.c.fill_round_rect(Rect::new(line.x, line.y, w, h), h / 2.0, ACCENT);
        }
        // Chapters, and A to B.
        if let Some(o) = &self.opened
            && long > 0.0
        {
            for (c, _) in &o.chapters {
                let x = line.x + line.w * (*c / long) as f32;
                ui.c.fill_rect(Rect::new(x - 0.5, line.y - 2.0, 1.5, h + 4.0), white(0.7));
            }
        }
        for t in [self.ab.0, self.ab.1].into_iter().flatten() {
            if long > 0.0 {
                let x = line.x + line.w * (t / long) as f32;
                ui.c.fill_rect(Rect::new(x - 1.0, line.y - 4.0, 2.0, h + 8.0), AMBER);
            }
        }
        if hot || self.hover_seek.is_some() {
            let x = line.x + line.w * part;
            ui.c.fill_ellipse(x, r.y + r.h / 2.0, 7.0, 7.0, TEXT);
        }
        if long > 0.0 {
            ui.hit(r, SEEK);
        }
    }

    /// The picture over the seek bar where the mouse is.
    fn draw_preview(&mut self, ui: &mut Ui<'_, '_>, seek: Rect, long: f64) {
        let (Some(part), Some((t, img))) = (self.hover_seek, &self.preview) else {
            return;
        };
        let (iw, ih) = img.size();
        let w = 192.0f32;
        let h = w * ih as f32 / iw.max(1) as f32;
        let x = (seek.x + seek.w * part - w / 2.0).clamp(seek.x - 60.0, seek.right() + 60.0 - w);
        let card = Rect::new(x - 4.0, seek.y - h - 40.0, w + 8.0, h + 34.0);
        ui.c.shadow(card, 10.0, 4.0, 16.0, Color::rgba(0, 0, 0, 0.6));
        ui.c.fill_round_rect(card, 10.0, Color::rgba(24, 24, 28, 0.96));
        ui.c.image(img, Rect::new(x, card.y + 4.0, w, h), 1.0);
        let at = f64::from(part) * long;
        let label = if (at - t).abs() > 1.0 {
            format!("{} (near {})", info::clock(at), info::clock(*t))
        } else {
            info::clock(at)
        };
        let st = ui.st;
        ui.text(
            &label,
            &st.small_c,
            Rect::new(x, card.bottom() - 26.0, w, 22.0),
            TEXT,
        );
    }

    /// The big round button, with light on its upper half, as Player's.
    fn draw_play(&mut self, ui: &mut Ui<'_, '_>, cx: f32, cy: f32, k: f32) {
        let held = ui.held(PLAY);
        let k = if held { k - 1.0 } else { k };
        let r = Rect::new(cx - k, cy - k, 2.0 * k, 2.0 * k);
        ui.c.shadow(r, k, 3.0, 12.0, ACCENT.with_alpha(0.35));
        let a = if ui.hot(PLAY) { 1.0 } else { 0.86 };
        ui.c.fill_ellipse(cx, cy, k, k, ACCENT.with_alpha(a));
        let top = Rect::new(cx - k * 0.80, cy - k * 0.94, k * 1.60, k * 1.05);
        ui.c.fill_round_rect_vgradient(top, k * 0.52, white(0.42), white(0.02));
        ui.c.stroke_ellipse(cx, cy, k - 0.5, k - 0.5, white(0.35), 1.0);
        let (glyph, at) = match self.playing() {
            true => ('\u{F8AE}', r),
            false => ('\u{F5B0}', Rect::new(r.x + 1.5, r.y, r.w, r.h)),
        };
        ui.glyph(glyph, &self.looks.play, at, TEXT);
        ui.hit(r, PLAY);
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        let r = Rect::new(area.x + 8.0, area.y + 8.0, area.w - 16.0, area.h - 16.0);
        ui.c.fill_round_rect(r, 12.0, CARD);
        ui.hit(r, PANEL);
        let title = match self.panel {
            Panel::List => "Playlist",
            Panel::Info => "Information",
            Panel::Adjust => "Colors and sound",
            Panel::None => "",
        };
        ui.text(
            title,
            &st.heading,
            Rect::new(r.x + 16.0, r.y + 10.0, r.w - 60.0, 28.0),
            TEXT,
        );
        ui.icon(
            Rect::new(r.right() - 42.0, r.y + 8.0, 34.0, 32.0),
            '\u{E711}',
            CLOSE_PANEL,
            Kind::Flat(false),
        );
        let body = Rect::new(r.x, r.y + 48.0, r.w, r.h - 56.0);
        match self.panel {
            Panel::List => self.draw_list(ui, body),
            Panel::Info => self.draw_info(ui, body),
            Panel::Adjust => {
                // As tall as what is in it.
                const TALL: f32 = 760.0;
                let most = (TALL - body.h).max(0.0);
                self.scroll = self.scroll.min(most);
                let at = self.scroll;
                ui.clip(body, |ui| self.draw_adjust(ui, body));
                if most > 0.0 {
                    ui.scrollbar(body, at / most, body.h / TALL, SCROLL);
                }
            }
            Panel::None => {}
        }
    }

    fn draw_list(&mut self, ui: &mut Ui<'_, '_>, body: Rect) {
        let st = ui.st;
        // Repeat and shuffle.
        let repeat = match self.settings.repeat {
            Repeat::One => '\u{E8ED}',
            _ => '\u{E8EE}',
        };
        let on = self.settings.repeat != Repeat::Off;
        ui.icon(
            Rect::new(body.x + 12.0, body.y, 34.0, 32.0),
            repeat,
            REPEAT,
            Kind::Flat(on),
        );
        ui.icon(
            Rect::new(body.x + 50.0, body.y, 34.0, 32.0),
            '\u{E8B1}',
            SHUFFLE,
            Kind::Flat(self.settings.shuffle),
        );
        let n = self.list.items.len();
        let count = match n {
            1 => "1 film".to_string(),
            n => format!("{n} films"),
        };
        ui.text(
            &count,
            &st.small_r,
            Rect::new(body.x, body.y + 6.0, body.w - 16.0, 20.0),
            MUTED,
        );
        let list = Rect::new(body.x + 6.0, body.y + 40.0, body.w - 12.0, body.h - 40.0);
        let most = (n as f32 * ROW_H - list.h).max(0.0);
        self.scroll = self.scroll.min(most);
        let scroll = self.scroll;
        let items = self.list.items.clone();
        let at = self.list.at;
        ui.clip(list, |ui| {
            for (i, f) in items.iter().enumerate() {
                let y = list.y + i as f32 * ROW_H - scroll;
                if y + ROW_H < list.y || y > list.bottom() {
                    continue;
                }
                let r = Rect::new(list.x, y, list.w, ROW_H - 2.0);
                let current = at == Some(i);
                if current {
                    ui.c.fill_round_rect(r, 8.0, SELECTED);
                }
                ui.plate(r, 8.0, (ROW, i), Kind::Flat(false));
                let num = format!("{}", i + 1);
                ui.text(
                    &num,
                    &st.small_r,
                    Rect::new(r.x, y + 8.0, 28.0, 18.0),
                    FAINT,
                );
                let color = if current { TEXT } else { MUTED };
                let name = playlist::name(f);
                ui.text(
                    &name,
                    &st.body,
                    Rect::new(r.x + 38.0, y + 7.0, r.w - 46.0, 20.0),
                    color,
                );
            }
        });
        if most > 0.0 {
            ui.scrollbar(list, scroll / most, list.h / (n as f32 * ROW_H), SCROLL);
        }
    }

    fn draw_info(&mut self, ui: &mut Ui<'_, '_>, body: Rect) {
        let st = ui.st;
        let Some(o) = self.opened.clone() else {
            ui.text(
                "Nothing is open.",
                &st.body,
                Rect::new(body.x + 16.0, body.y, body.w - 32.0, 22.0),
                MUTED,
            );
            return;
        };
        let bw = ui.button_w("Copy");
        ui.button(
            Rect::new(body.x + 16.0, body.y, bw, 30.0),
            "Copy",
            COPY_INFO,
            Kind::Normal,
        );
        let sections = info::sections(&o, &self.playing_rows());
        let area = Rect::new(body.x + 16.0, body.y + 42.0, body.w - 28.0, body.h - 42.0);
        let rows: usize = sections.iter().map(|s| s.1.len() + 2).sum();
        let tall = rows as f32 * 22.0;
        let most = (tall - area.h).max(0.0);
        self.scroll = self.scroll.min(most);
        let scroll = self.scroll;
        ui.clip(area, |ui| {
            let mut y = area.y - scroll;
            let kw = 104.0f32.min(area.w * 0.4);
            for (head, rows) in &sections {
                ui.text(head, &st.strong, Rect::new(area.x, y, area.w, 20.0), TEXT);
                y += 24.0;
                for (k, v) in rows {
                    ui.text(k, &st.small, Rect::new(area.x, y, kw, 20.0), MUTED);
                    ui.text(
                        v,
                        &st.small,
                        Rect::new(area.x + kw, y, area.w - kw - 12.0, 20.0),
                        TEXT,
                    );
                    y += 22.0;
                }
                y += 20.0;
            }
        });
        if most > 0.0 {
            ui.scrollbar(area, scroll / most, area.h / tall, SCROLL);
        }
    }

    fn draw_adjust(&mut self, ui: &mut Ui<'_, '_>, body: Rect) {
        let st = ui.st;
        self.sliders.clear();
        let x = body.x + 16.0;
        let w = body.w - 32.0;
        let mut y = body.y - self.scroll;
        ui.text("Picture", &st.strong, Rect::new(x, y, w, 20.0), TEXT);
        y += 28.0;
        let l = self.look;
        let rows = [
            (
                "Brightness",
                l.brightness / 2.0,
                format!("{:.0} %", l.brightness * 100.0),
            ),
            (
                "Contrast",
                l.contrast / 2.0,
                format!("{:.0} %", l.contrast * 100.0),
            ),
            (
                "Saturation",
                l.saturation / 3.0,
                format!("{:.0} %", l.saturation * 100.0),
            ),
            ("Gamma", (l.gamma - 0.1) / 2.9, format!("{:.2}", l.gamma)),
        ];
        for (i, (name, part, value)) in rows.into_iter().enumerate() {
            self.slider(ui, i, name, &value, part, Rect::new(x, y, w, 34.0));
            y += 38.0;
        }
        y += 10.0;
        ui.text("Sound", &st.strong, Rect::new(x, y, w, 20.0), TEXT);
        y += 28.0;
        // Presets, as buttons in rows.
        let mut px = x;
        for (i, (name, g)) in PRESETS.iter().enumerate() {
            let on = match self.settings.equalizer {
                Some(e) => e == *g,
                None => i == 0,
            };
            let bw = ui.button_w(name) - 8.0;
            if px + bw > x + w {
                px = x;
                y += 34.0;
            }
            ui.button(
                Rect::new(px, y, bw, 28.0),
                name,
                (PRESET, i),
                Kind::Toggle(on),
            );
            px += bw + 6.0;
        }
        y += 40.0;
        let g = self.settings.equalizer.unwrap_or([0.0; 10]);
        for (i, f) in engine::BANDS.iter().enumerate() {
            let name = if *f >= 1000 {
                format!("{} kHz", f / 1000)
            } else {
                format!("{f} Hz")
            };
            let value = format!("{:+.0} dB", g[i]);
            let part = g[i] / 40.0 + 0.5;
            self.slider(ui, 4 + i, &name, &value, part, Rect::new(x, y, w, 30.0));
            y += 32.0;
        }
        y += 8.0;
        let on = self.settings.normalize;
        let r = Rect::new(x, y, w, 32.0);
        ui.plate(r, 8.0, NORMALIZE, Kind::Flat(on));
        let mark = if on { '\u{E73A}' } else { '\u{E739}' };
        ui.glyph(
            mark,
            &st.glyph,
            Rect::new(x + 4.0, y, 24.0, 32.0),
            if on { ACCENT } else { MUTED },
        );
        ui.text(
            "Even out the loudness",
            &st.body,
            Rect::new(x + 34.0, y + 6.0, w - 40.0, 20.0),
            TEXT,
        );
        y += 44.0;
        let bw = ui.button_w("Reset");
        ui.button(Rect::new(x, y, bw, 32.0), "Reset", RESET, Kind::Normal);
    }

    fn slider(
        &mut self,
        ui: &mut Ui<'_, '_>,
        i: usize,
        name: &str,
        value: &str,
        part: f32,
        r: Rect,
    ) {
        let st = ui.st;
        let lw = 92.0;
        let vw = 64.0;
        ui.text(name, &st.small, Rect::new(r.x, r.y + 7.0, lw, 20.0), MUTED);
        ui.text(
            value,
            &st.small_r,
            Rect::new(r.right() - vw, r.y + 7.0, vw, 20.0),
            TEXT,
        );
        let t = Rect::new(
            r.x + lw,
            r.y + r.h / 2.0 - 2.0,
            (r.w - lw - vw - 12.0).max(10.0),
            4.0,
        );
        let part = part.clamp(0.0, 1.0);
        ui.c.fill_round_rect(t, 2.0, white(0.18));
        ui.c.fill_round_rect(Rect::new(t.x, t.y, (t.w * part).max(4.0), 4.0), 2.0, ACCENT);
        let id = (SLIDER, i);
        let k = if ui.hot(id) { 7.0 } else { 5.5 };
        ui.c.fill_ellipse(t.x + t.w * part, t.y + 2.0, k, k, TEXT);
        let hit = Rect::new(t.x - 8.0, r.y, t.w + 16.0, r.h);
        ui.hit(hit, id);
        self.sliders.push((i, t));
    }
}
