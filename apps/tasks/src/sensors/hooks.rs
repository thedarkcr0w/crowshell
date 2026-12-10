//! Where the rest of Tasks meets the sensors: when to read them, and the command bar.

use crate::chrome::Command;
use crate::perf_page::Device;
use crate::view::Page;
use crate::{Cmd, Model};

use super::{Cmd as Do, Tab, scope};

impl Model {
    /// Reads sensors while a page shows them, and lets the workers go otherwise.
    pub fn sensors_tick(&mut self) {
        let what = match self.page {
            Page::Sensors => scope::ALL,
            Page::Performance => match self.perf.device {
                Device::Cpu => scope::CPU,
                Device::Memory => scope::MEMORY,
                Device::Disk => scope::DISK,
                Device::Network => scope::NET,
                Device::Gpu => scope::GPU,
            },
            _ => 0,
        };
        // A log goes on while the window shows another page.
        let what = if self.sensors.logging() {
            scope::ALL
        } else {
            what
        };
        self.sensors.want(what, self.win);
        self.sensors.tick();
    }

    /// A worker has something: take it; whether the page shows it.
    pub fn sensors_ready(&mut self) -> bool {
        let sensors = self.sensors.take(self.settings.tasks_update_ms == 0);
        let latency = self.sensors.latency.take();
        if self.page == Page::Details {
            self.take_command_lines();
            return true;
        }
        match self.page {
            Page::Sensors => match self.sensors.tab {
                Tab::Sensors => sensors,
                Tab::Latency => latency,
            },
            Page::Performance => sensors,
            _ => false,
        }
    }

    /// The table of sensors is on screen.
    pub fn sensors_shown(&self) -> bool {
        self.page == Page::Sensors && self.sensors.tab == Tab::Sensors
    }

    pub fn sensors_commands(&self) -> Vec<Command> {
        let b = |what: Do, glyph: char, label: &str, on: bool| Command {
            cmd: Cmd::Sensors(what),
            glyph,
            label: label.into(),
            enabled: true,
            on,
        };
        let copy = b(Do::Copy, '\u{E8C8}', "Copy", false);
        match self.sensors.tab {
            Tab::Sensors => vec![
                b(Do::Reset, '\u{E72C}', "Reset min/max", false),
                copy,
                b(Do::Save, '\u{E74E}', "Save as CSV", false),
                b(
                    Do::Log,
                    '\u{E7C8}',
                    if self.sensors.logging() {
                        "Stop logging"
                    } else {
                        "Log to CSV"
                    },
                    self.sensors.logging(),
                ),
            ],
            Tab::Latency => {
                let run = self.sensors.latency.running();
                vec![
                    copy,
                    if run {
                        b(Do::Run, '\u{E71A}', "Cancel", true)
                    } else {
                        b(Do::Run, '\u{E768}', "Run", false)
                    },
                ]
            }
        }
    }
}
