//! Settings > Network: every adapter, connected ones first, with kind, link speed, addresses,
//! gateway, DNS and MAC; "Copy" puts an adapter's details on the clipboard.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{FAINT, FONT, FONT_ICONS, GREEN, MUTED, TEXT};
use crow_win32::adapters::{self, Adapter, Kind};

const GAP: f32 = 10.0;
const LINE: f32 = 20.0;
const OFF_H: f32 = 52.0;
const LINKS_H: f32 = 52.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Copy(usize),
    Link(usize),
}

pub const LINKS: [(&str, &str); 3] = [
    ("Network settings", "ms-settings:network-status"),
    (
        "Advanced network settings",
        "ms-settings:network-advancedsettings",
    ),
    ("Adapter options", "ncpa.cpl"),
];

struct Styles {
    name: TextStyle,
    sub: TextStyle,
    label: TextStyle,
    value: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct NetworkPage {
    list: Vec<Adapter>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn facts(a: &Adapter) -> Vec<(&'static str, String)> {
    let mut f = Vec::new();
    if let Some(s) = a.speed {
        f.push(("Link speed", adapters::speed_text(s)));
    }
    if !a.ipv4.is_empty() {
        f.push((
            "IPv4",
            a.ipv4
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    let v6: Vec<String> = a
        .ipv6
        .iter()
        .filter(|i| !i.is_unicast_link_local())
        .take(2)
        .map(|i| i.to_string())
        .collect();
    if !v6.is_empty() {
        f.push(("IPv6", v6.join(", ")));
    }
    if !a.gateways.is_empty() {
        f.push((
            "Gateway",
            a.gateways
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if !a.dns.is_empty() {
        f.push((
            "DNS servers",
            a.dns
                .iter()
                .take(3)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if !a.mac.is_empty() {
        f.push(("Physical address", a.mac.clone()));
    }
    f
}

impl NetworkPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            list: adapters::list(),
            st: Styles {
                name: r.text_style(FONT, 13.5, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                label: r.text_style(FONT, 11.0, N, Align::Leading)?,
                value: r.text_style(FONT, 12.0, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        })
    }

    pub fn refresh(&mut self) {
        self.list = adapters::list();
    }

    fn card_h(a: &Adapter) -> f32 {
        if !a.up {
            return OFF_H;
        }
        let rows = facts(a).len().div_ceil(2) as f32;
        64.0 + rows * (LINE * 2.0 + 6.0) + 8.0
    }

    fn cards(&self, area: Rect) -> Vec<Rect> {
        let mut y = area.y;
        self.list
            .iter()
            .map(|a| {
                let r = Rect::new(area.x, y, area.w, Self::card_h(a));
                y += r.h + GAP;
                r
            })
            .collect()
    }

    pub fn content_height(&self) -> f32 {
        self.list.iter().map(|a| Self::card_h(a) + GAP).sum::<f32>() + LINKS_H + 16.0
    }

    fn copy_button(card: Rect) -> Rect {
        Rect::new(card.right() - 16.0 - 72.0, card.y + 14.0, 72.0, 30.0)
    }

    fn links(&self, area: Rect) -> Vec<Rect> {
        let y = area.y + self.list.iter().map(|a| Self::card_h(a) + GAP).sum::<f32>() + 6.0;
        let w = (area.w - 16.0) / 3.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        for (i, (a, r)) in self.list.iter().zip(self.cards(area)).enumerate() {
            if a.up && Self::copy_button(r).contains(x, y) {
                return Some(Hit::Copy(i));
            }
        }
        self.links(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    pub fn details(&self, i: usize) -> Option<String> {
        let a = self.list.get(i)?;
        let mut s = format!("{}\n{}\n", a.name, a.description);
        for (l, v) in facts(a) {
            s.push_str(&format!("{l}: {v}\n"));
        }
        Some(s)
    }

    pub fn summary(&self) -> String {
        let up = self.list.iter().filter(|a| a.up).count();
        format!("{} adapters · {up} connected", self.list.len())
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>, copied: Option<usize>) {
        for (i, (a, r)) in self.list.iter().zip(self.cards(area)).enumerate() {
            c.fill_round_rect(r, 14.0, CARD);
            let glyph = match a.kind {
                Kind::WiFi => "\u{E701}",
                Kind::Cellular => "\u{EC3B}",
                _ => "\u{E839}",
            };
            let ir = Rect::new(r.x + 14.0, r.y + if a.up { 14.0 } else { 10.0 }, 32.0, 32.0);
            c.fill_round_rect(
                ir,
                9.0,
                if a.up {
                    Color::rgba(48, 209, 88, 0.16)
                } else {
                    Color::rgba(255, 255, 255, 0.06)
                },
            );
            c.text(
                &utf16(glyph),
                &self.st.glyph,
                ir,
                if a.up { GREEN } else { FAINT },
            );
            let tx = r.x + 58.0;
            let tw = r.w - 58.0 - 110.0;
            if !a.up {
                c.text(
                    &utf16(&a.name),
                    &self.st.name,
                    Rect::new(tx, r.y, tw * 0.4, OFF_H),
                    MUTED,
                );
                c.text(
                    &utf16(&format!("Not connected · {}", a.description)),
                    &self.st.sub,
                    Rect::new(tx + tw * 0.4, r.y, tw * 0.6 + 90.0, OFF_H),
                    FAINT,
                );
                continue;
            }
            c.text(
                &utf16(&a.name),
                &self.st.name,
                Rect::new(tx, r.y + 12.0, tw, 22.0),
                TEXT,
            );
            let status = if a.gateways.is_empty() {
                "Connected (local only)"
            } else {
                "Connected"
            };
            c.text(
                &utf16(&format!(
                    "{} · {} · {}",
                    status,
                    a.kind.label(),
                    a.description
                )),
                &self.st.sub,
                Rect::new(tx, r.y + 34.0, tw, 18.0),
                MUTED,
            );
            let b = Self::copy_button(r);
            c.fill_round_rect(
                b,
                8.0,
                if hover == Some(Hit::Copy(i)) {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                },
            );
            c.text(
                &utf16(if copied == Some(i) { "Copied" } else { "Copy" }),
                &self.st.button,
                b,
                TEXT,
            );
            let col_w = (r.w - 32.0) / 2.0;
            for (k, (l, v)) in facts(a).iter().enumerate() {
                let x = r.x + 16.0 + (k % 2) as f32 * col_w;
                let y = r.y + 64.0 + (k / 2) as f32 * (LINE * 2.0 + 6.0);
                c.text(
                    &utf16(l),
                    &self.st.label,
                    Rect::new(x, y, col_w - 12.0, LINE),
                    FAINT,
                );
                c.text(
                    &utf16(v),
                    &self.st.value,
                    Rect::new(x, y + LINE - 2.0, col_w - 12.0, LINE),
                    TEXT,
                );
            }
        }
        for (i, r) in self.links(area).iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}
