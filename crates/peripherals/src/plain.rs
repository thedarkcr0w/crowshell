//! The mice and keyboards no file here knows: what Windows says of them.

use crate::{Connection, Control, Device, Info, Kind, Peripheral, Result, Section, Setting, Sheet};

struct Plain(Info);

impl Peripheral for Plain {
    fn info(&self) -> &Info {
        &self.0
    }

    fn sheet(&mut self) -> Result<Sheet> {
        let fact = |title: &str, v: String| Setting {
            id: String::new(),
            title: title.into(),
            sub: String::new(),
            control: Control::Fact(v),
        };
        let mut about = Vec::new();
        if !self.0.maker.is_empty() {
            about.push(fact("Made by", self.0.maker.clone()));
        }
        let (v, p) = self.0.usb;
        about.push(fact("Device number", format!("{v:04X}:{p:04X}")));
        Ok(Sheet {
            notes: vec![
                "CrowShell doesn't know what can be set on this one itself. What Windows sets for \
                 all of them is on the page before, and goes for it too."
                    .into(),
            ],
            sections: vec![Section {
                title: "About".into(),
                settings: about,
                ..Default::default()
            }],
            lights: None,
        })
    }
}

/// The mice and keyboards among these devices that are not one of `known` (pure; unit tested).
fn rest(devices: &[Device], known: &[(u16, u16)]) -> Vec<Info> {
    let mut out: Vec<(u32, Info)> = Vec::new();
    for d in devices {
        let kind = match (d.usage_page, d.usage) {
            (1, 2) => Kind::Mouse,
            (1, 6) => Kind::Keyboard,
            _ => continue,
        };
        let usb = (d.vendor, d.product);
        // What programs make up (G HUB has a keyboard of its own) has no name.
        if known.contains(&usb) || d.name.is_empty() {
            continue;
        }
        // The first interface tells what it is: gaming keyboards have a mouse in them too, and
        // mice a keyboard.
        let place = place_of(&d.path);
        if let Some((first, info)) = out.iter_mut().find(|(_, i)| i.usb == usb) {
            if place < *first {
                (*first, info.kind) = (place, kind);
            }
            continue;
        }
        out.push((
            place,
            Info {
                id: format!("{:04x}:{:04x}", d.vendor, d.product),
                name: named(&d.maker, &d.name),
                maker: d.maker.clone(),
                kind,
                connection: connection(d),
                usb,
                ..Default::default()
            },
        ));
    }
    out.into_iter().map(|o| o.1).collect()
}

pub fn find(devices: &[Device], known: &[(u16, u16)]) -> Vec<Box<dyn Peripheral>> {
    rest(devices, known)
        .into_iter()
        .map(|i| Box::new(Plain(i)) as Box<dyn Peripheral>)
        .collect()
}

/// Which interface and collection of a device a path is of.
fn place_of(path: &str) -> u32 {
    let p = path.to_ascii_lowercase();
    let after = |key: &str| {
        let at = p.find(key)? + key.len();
        u32::from_str_radix(p.get(at..at + 2)?, 16).ok()
    };
    after("&mi_").unwrap_or(0) << 8 | after("&col").unwrap_or(0)
}

/// With the maker's name, unless it is in there already, or is no name.
fn named(maker: &str, name: &str) -> String {
    match maker.is_empty() || name.to_lowercase().contains(&maker.to_lowercase()) {
        true => name.to_string(),
        false => format!("{maker} {name}"),
    }
}

fn connection(d: &Device) -> Connection {
    let path = d.path.to_ascii_lowercase();
    let name = d.name.to_lowercase();
    // The HID services of Bluetooth: Low Energy's, and the other's.
    if path.contains("{00001812-") || path.contains("{00001124-") {
        return Connection::Bluetooth;
    }
    match ["receiver", "2.4g", "dongle", "wireless"]
        .iter()
        .any(|w| name.contains(w))
    {
        true => Connection::Receiver,
        false => Connection::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(path: &str, usb: (u16, u16), usage: u16, maker: &str, name: &str) -> Device {
        Device {
            path: path.into(),
            vendor: usb.0,
            product: usb.1,
            usage_page: 1,
            usage,
            maker: maker.into(),
            name: name.into(),
        }
    }

    #[test]
    fn what_is_left_over() {
        let (keys, mouse, ours) = ((0x3837, 0x300D), (0x3151, 0x5007), (0x046D, 0xC54D));
        let all = [
            device(r"\\?\HID#A&MI_02&Col02#1", keys, 2, "MCHOSE", "Mix 87"),
            device(r"\\?\HID#A&MI_00#1\KBD", keys, 6, "MCHOSE", "Mix 87"),
            device(
                r"\\?\HID#B&MI_01&Col03#1\KBD",
                mouse,
                6,
                "",
                "AJAZZ 2.4G 8K",
            ),
            device(r"\\?\HID#B&MI_00#1", mouse, 2, "", "AJAZZ 2.4G 8K"),
            device(r"\\?\HID#C&MI_00#1", ours, 2, "Logitech", "USB Receiver"),
            device(r"\\?\HID#D#2&1#{x}\KBD", (0x046D, 0xC232), 6, "", ""),
        ];
        let r = rest(&all, &[ours]);
        let got: Vec<_> = r.iter().map(|i| (i.name.as_str(), i.kind)).collect();
        assert_eq!(
            got,
            [
                ("MCHOSE Mix 87", Kind::Keyboard),
                ("AJAZZ 2.4G 8K", Kind::Mouse)
            ]
        );
        assert_eq!(r[1].connection, Connection::Receiver);
    }
}
