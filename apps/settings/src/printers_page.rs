//! Settings > Printers: the printers, which one is the default, their queues and properties,
//! adding and removing one. The windows that open are Windows' print service's own
//! (`printui.dll`), which need no Explorer.

use crow_win32::Win;
use crow_win32::printers::{self, Dialog, Printer};

use crate::page::{Armed, Group, Note, Row, Source, Tone, button, primary};

#[derive(Default)]
pub struct Printers {
    list: Vec<Printer>,
    armed: Armed,
}

const ADD: usize = 1;
const SPOOLER: usize = 2;
/// Printer `i`'s buttons: `PRINTER_ID + 10 * i` plus one of these.
const PRINTER_ID: usize = 100;
const DEFAULT: usize = 0;
const QUEUE: usize = 1;
const TEST: usize = 2;
const PROPERTIES: usize = 3;
const REMOVE: usize = 4;

impl Source for Printers {
    fn groups(&mut self) -> Vec<Group> {
        let mut rows = Vec::new();
        self.list = match printers::list() {
            Ok(l) => l,
            Err(_) => {
                let off = Row::new(
                    '\u{E7BA}',
                    "Windows' print service is off",
                    "Turn on \u{201C}Print Spooler\u{201D} to see and add printers",
                );
                rows.push(off.with(vec![button("Background services", SPOOLER)]));
                Vec::new()
            }
        };
        for (i, p) in self.list.iter().enumerate() {
            let id = PRINTER_ID + 10 * i;
            let mut sub = match (p.trouble, p.jobs) {
                (Some(t), _) => t.to_string(),
                (None, 0) => "Ready".into(),
                (None, 1) => "1 document waiting".into(),
                (None, n) => format!("{n} documents waiting"),
            };
            if p.default {
                sub.insert_str(0, "Default \u{B7} ");
            }
            sub.push_str(&format!(" \u{B7} {}", p.driver));
            let mut buttons = Vec::new();
            if !p.default {
                buttons.push(button("Make default", id + DEFAULT));
            }
            buttons.push(button("Queue", id + QUEUE));
            buttons.push(button("Test page", id + TEST));
            buttons.push(button("Properties", id + PROPERTIES));
            buttons.push(self.armed.button("Remove", id + REMOVE));
            let tone = match p.trouble {
                Some(_) => Tone::Warning,
                None => Tone::Plain,
            };
            rows.push(Row::new('\u{E749}', &p.name, sub).tone(tone).with(buttons));
        }
        let add = Row::new(
            '\u{E710}',
            "Add a printer",
            "Looks for printers nearby and on the network, or by address",
        );
        rows.push(add.with(vec![primary("Add", ADD)]));
        vec![Group::new("", rows)]
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        match id {
            ADD => {
                return printers::add()
                    .err()
                    .map(|e| (format!("Can't add a printer: {}", e.message()), true));
            }
            SPOOLER => {
                crate::go(win, crate::SEC_BACKGROUND);
                return None;
            }
            _ => {}
        }
        let (i, what) = (id.checked_sub(PRINTER_ID)? / 10, id % 10);
        if what == REMOVE && !self.armed.click(id, win) {
            return None;
        }
        let p = self.list.get(i)?;
        let r = match what {
            DEFAULT => printers::set_default(&p.name),
            QUEUE => printers::open(&p.name, Dialog::Queue),
            TEST => printers::open(&p.name, Dialog::TestPage),
            REMOVE => printers::open(&p.name, Dialog::Remove),
            _ => printers::open(&p.name, Dialog::Properties),
        };
        r.err()
            .map(|e| (format!("{}: {}", p.name, e.message()), true))
    }
}
