//! Devices that follow the HID lighting standard (LampArray).

use std::time::Duration;

use crow_win32::hid::Device;
use crow_win32::lamparray::{self, Attributes, Lamp, LampArray};

use super::{Lights, Result};
use crate::{Info, Kind, Rgb};

/// ITE Tech: the lighting chips on Gigabyte's boards, among others.
const ITE: u16 = 0x048D;
/// Positions are read for at most this many lights (a keyboard has about a hundred).
const MOST: u16 = 512;

struct Standard {
    info: Info,
    device: LampArray,
    frame: Duration,
    /// The device shows what we send, not its own effects.
    taken: bool,
}

pub fn find(connected: &[Device]) -> Vec<Box<dyn Lights>> {
    let board = crow_win32::sysinfo::board().board;
    connected
        .iter()
        .filter(|d| lamparray::is_one(d))
        .filter_map(|d| {
            let device = LampArray::open(&d.path).ok()?;
            let a = device.attributes();
            if a.lamps == 0 {
                return None;
            }
            let lights = positions(a, &device.lamps(MOST));
            let (name, kind) = name(d, a.kind, &board);
            let note = if kind == Kind::Motherboard && a.lamps == 1 {
                "The board and everything plugged into its light headers (fans, strips) change \
                 together"
            } else {
                ""
            };
            Some(Box::new(Standard {
                info: Info {
                    id: format!("hid-{:04x}-{:04x}", d.vendor, d.product),
                    name,
                    kind,
                    lights,
                    via: "Windows' lighting standard (HID LampArray)",
                    note: note.into(),
                    windows_too: lamparray::windows_lighting(&d.path),
                    consent: false,
                },
                device,
                frame: frame_time(a.interval_us),
                taken: false,
            }) as Box<dyn Lights>)
        })
        .collect()
}

/// Thirty a second, or as many as the device takes.
fn frame_time(interval_us: u32) -> Duration {
    Duration::from_micros(u64::from(interval_us).clamp(33_000, 1_000_000))
}

/// Where the lights are from left to right; spread evenly where the device does not say.
fn positions(a: Attributes, lamps: &[Lamp]) -> Vec<f32> {
    let width = lamps
        .iter()
        .map(|l| l.at.0)
        .max()
        .unwrap_or(0)
        .max(a.size.0);
    (0..a.lamps)
        .map(|i| {
            let even = f32::from(i) / f32::from(a.lamps);
            match lamps.iter().find(|l| l.id == i) {
                Some(l) if width > 0 => (l.at.0 as f32 / width as f32).clamp(0.0, 1.0),
                _ => even,
            }
        })
        .collect()
}

fn name(d: &Device, kind: u32, board: &str) -> (String, Kind) {
    // The chip on the motherboard calls itself "GIGABYTE Device".
    if d.vendor == ITE && kind == 7 && !board.is_empty() {
        return (short_board(board), Kind::Motherboard);
    }
    let kind = match kind {
        1 => Kind::Keyboard,
        2 => Kind::Mouse,
        3 => Kind::Controller,
        7 => Kind::Case,
        11 => Kind::Headset,
        _ => Kind::Other,
    };
    let name = if d.name.is_empty() {
        "Lighting device".to_string()
    } else if d.maker.is_empty() || d.name.starts_with(&d.maker) {
        d.name.clone()
    } else {
        format!("{} {}", d.maker, d.name)
    };
    (name, kind)
}

/// "Gigabyte Technology Co., Ltd. X870E AORUS PRO ICE" as people call it.
pub fn short_board(board: &str) -> String {
    let long = [
        ("Gigabyte Technology Co., Ltd.", "Gigabyte"),
        ("ASUSTeK COMPUTER INC.", "ASUS"),
        ("Micro-Star International Co., Ltd.", "MSI"),
    ];
    for (l, s) in long {
        if let Some(rest) = board.strip_prefix(l) {
            return format!("{s}{rest}");
        }
    }
    board.to_string()
}

impl Lights for Standard {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        let tell = |e: crow_win32::Error| e.message();
        if !self.taken {
            self.device.set_autonomous(false).map_err(tell)?;
            self.taken = true;
        }
        let plain: Vec<_> = colors.iter().map(|c| (c.0, c.1, c.2)).collect();
        match plain.as_slice() {
            [] => Ok(()),
            [first, rest @ ..] if rest.iter().all(|c| c == first) => self.device.set_all(*first),
            all => self.device.set_colors(all),
        }
        .map_err(tell)
    }

    fn release(&mut self) -> Result<()> {
        self.taken = false;
        self.device.set_autonomous(true).map_err(|e| e.message())
    }

    fn frame(&self) -> Option<Duration> {
        Some(self.frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_lights_are() {
        let a = Attributes {
            lamps: 4,
            size: (100, 0, 0),
            ..Default::default()
        };
        let lamp = |id, x| Lamp {
            id,
            at: (x, 0, 0),
            programmable: true,
        };
        let p = positions(a, &[lamp(0, 100), lamp(2, 25)]);
        assert_eq!(p, [1.0, 0.25, 0.25, 0.75]);
        assert_eq!(positions(a, &[]), [0.0, 0.25, 0.5, 0.75]);
        // This PC's board: one light in the corner.
        let one = Attributes { lamps: 1, ..a };
        assert_eq!(positions(one, &[lamp(0, 0)]), [0.0]);
    }

    #[test]
    fn names() {
        let ite = Device {
            vendor: ITE,
            maker: "ITE Tech. Inc.".into(),
            name: "GIGABYTE Device".into(),
            ..Default::default()
        };
        let board = "Gigabyte Technology Co., Ltd. X870E AORUS PRO ICE";
        let want = "Gigabyte X870E AORUS PRO ICE".to_string();
        assert_eq!(name(&ite, 7, board), (want, Kind::Motherboard));
        let kb = Device {
            vendor: 0x1532,
            maker: "Razer".into(),
            name: "Razer Huntsman".into(),
            ..Default::default()
        };
        assert_eq!(
            name(&kb, 1, board),
            ("Razer Huntsman".into(), Kind::Keyboard)
        );
    }

    #[test]
    fn frame_times() {
        assert_eq!(frame_time(300), Duration::from_millis(33));
        assert_eq!(frame_time(50_000), Duration::from_millis(50));
        assert_eq!(frame_time(u32::MAX), Duration::from_secs(1));
    }
}
