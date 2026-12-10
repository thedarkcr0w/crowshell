//! LibreHardwareMonitor's web server (its Options > Remote Web Server > Run), which lists
//! every sensor (`/data.json`) and sets fans (`/Sensor?action=Set&id=...&value=45`, or
//! `value=null` to give one back). Only this PC is asked, on the port it uses unless told
//! otherwise.
//!
//! <https://github.com/LibreHardwareMonitor/LibreHardwareMonitor>

use crow_lighting::http;
use crow_lighting::json::Json;

use super::{Backend, Result, limit_of};
use crate::{Can, Fan, Need, Now, Reading, Temp, floor_of, plausible, slug};

const PORT: u16 = 8085;
const VIA: &str = "LibreHardwareMonitor";

/// One sensor of the tree.
#[derive(Clone, Debug, PartialEq)]
struct Sensor {
    /// "/lpc/it8696e/0/fan/1"
    path: String,
    kind: String,
    name: String,
    /// The hardware it belongs to.
    device: String,
    value: Option<f64>,
}

pub struct Monitor {
    fans: Vec<Fan>,
    /// Of each fan: the sensor with its speed, and the one that sets it.
    paths: Vec<(Option<String>, Option<String>)>,
    /// The graphics card's own are left out.
    without_nvidia: bool,
}

impl Monitor {
    /// `Ok(None)` when it doesn't run.
    pub fn open(without_nvidia: bool) -> std::result::Result<Option<Self>, Need> {
        if http::connect(PORT).is_err() {
            return Ok(None);
        }
        let all = match sensors() {
            Ok(all) => all,
            Err(e) if e.contains(" 401") => {
                return Err(Need {
                    title: "LibreHardwareMonitor asks for a password".into(),
                    text: "Turn the password of its web server off, and CrowShell can set the \
                           fans it knows"
                        .into(),
                    help: None,
                });
            }
            // Something else is at this port.
            Err(_) => return Ok(None),
        };
        let (fans, paths) = pair(&all, without_nvidia);
        Ok((!all.is_empty()).then_some(Self {
            fans,
            paths,
            without_nvidia,
        }))
    }

    fn reading(&self, all: &[Sensor]) -> Reading {
        let value = |path: &Option<String>| {
            let path = path.as_ref()?;
            all.iter().find(|s| s.path == *path)?.value
        };
        let fans = self
            .paths
            .iter()
            .map(|(speed, control)| Now {
                rpm: value(speed).filter(|v| *v >= 0.0).map(|v| v.round() as u32),
                percent: value(control)
                    .filter(|v| (0.0..=100.0).contains(v))
                    .map(|v| v.round() as u8),
                manual: None,
            })
            .collect();
        let temps = all
            .iter()
            .filter(|s| s.kind == "Temperature")
            .filter(|s| !(self.without_nvidia && of_nvidia(s)))
            .map(|s| Temp {
                id: id_of(&s.path),
                name: format!("{} ({})", s.name, s.device),
                value: s.value.and_then(|v| plausible(v as f32)),
                limit: limit(s),
            })
            .collect();
        Reading { fans, temps }
    }

    fn command(&self, i: usize, value: &str) -> Result<()> {
        let path = self.paths.get(i).and_then(|p| p.1.as_ref());
        let path = path.ok_or("it can't be set")?;
        let what = format!("/Sensor?action=Set&id={}&value={value}", escaped(path));
        let said = http::request(PORT, "POST", &what, "")?;
        let answer = Json::parse(&said).ok_or("LibreHardwareMonitor gave no answer")?;
        match answer.get("result").and_then(Json::text) {
            Some("ok") => Ok(()),
            _ => Err("LibreHardwareMonitor refused".into()),
        }
    }
}

impl Backend for Monitor {
    fn fans(&self) -> &[Fan] {
        &self.fans
    }

    fn read(&mut self) -> Result<Reading> {
        Ok(self.reading(&sensors()?))
    }

    fn set(&mut self, i: usize, percent: u8) -> Result<()> {
        self.command(i, &percent.to_string())
    }

    fn give_back(&mut self, i: usize) -> Result<()> {
        self.command(i, "null")
    }
}

fn sensors() -> Result<Vec<Sensor>> {
    let text = http::request(PORT, "GET", "/data.json", "")?;
    let tree = Json::parse(text.trim_start_matches('\u{FEFF}')).ok_or("it isn't JSON")?;
    let mut out = Vec::new();
    walk(&tree, "", &mut out);
    Ok(out)
}

fn walk(node: &Json, device: &str, out: &mut Vec<Sensor>) {
    let text = |k: &str| node.get(k).and_then(Json::text);
    let name = text("Text").unwrap_or_default();
    if let (Some(path), Some(kind)) = (text("SensorId"), text("Type")) {
        out.push(Sensor {
            path: path.into(),
            kind: kind.into(),
            name: name.trim().into(),
            device: device.into(),
            value: match node.get("RawValue") {
                Some(Json::Number(v)) => Some(*v),
                _ => text("Value").and_then(number),
            },
        });
    }
    let device = match text("HardwareId") {
        Some(_) => name,
        None => device,
    };
    if let Some(Json::List(children)) = node.get("Children") {
        for c in children {
            walk(c, device, out);
        }
    }
}

/// "1012 RPM", "45.5 %", "61,5 °C"
fn number(s: &str) -> Option<f64> {
    let n: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || ".,-".contains(*c))
        .collect();
    n.replace(',', ".").parse().ok()
}

fn of_nvidia(s: &Sensor) -> bool {
    s.path.starts_with("/gpu-nvidia")
}

fn id_of(path: &str) -> String {
    format!("lhm-{}", slug(path))
}

fn limit(s: &Sensor) -> Option<f32> {
    if s.path.contains("cpu/") && !s.path.starts_with("/lpc") {
        return limit_of("cpu").filter(|_| {
            limit_of(&format!("cpu {}", s.name)).is_some() // not a limit itself
        });
    }
    limit_of(&s.name).or_else(|| match s.path.starts_with("/gpu-") {
        true => limit_of(&format!("gpu {}", s.name)),
        false => None,
    })
}

/// The path of the control that belongs to a fan: the two are numbered alike.
fn control_of(fan: &str) -> Option<String> {
    let (head, n) = fan.rsplit_once('/')?;
    let head = head.strip_suffix("/fan")?;
    Some(format!("{head}/control/{n}"))
}

type Paths = (Option<String>, Option<String>);

/// Every fan with its control, and controls that have no fan's speed.
fn pair(all: &[Sensor], without_nvidia: bool) -> (Vec<Fan>, Vec<Paths>) {
    let (mut fans, mut paths) = (Vec::new(), Vec::new());
    let ours = |s: &&Sensor| !(without_nvidia && of_nvidia(s));
    let find = |path: &str| all.iter().find(|s| s.path == path && s.kind == "Control");
    let mut push = |s: &Sensor, speed: Option<&Sensor>, control: Option<&Sensor>| {
        fans.push(Fan {
            id: id_of(&s.path),
            name: s.name.clone(),
            via: VIA,
            can: match control {
                Some(_) => Can::Yes,
                None => Can::No("It can't be set".into()),
            },
            floor: floor_of(&s.name),
            may_stop: false,
        });
        paths.push((
            speed.map(|s| s.path.clone()),
            control.map(|s| s.path.clone()),
        ));
    };
    let mut paired = Vec::new();
    for s in all.iter().filter(|s| s.kind == "Fan").filter(ours) {
        let control = control_of(&s.path).and_then(|p| find(&p));
        paired.extend(control.map(|c| c.path.clone()));
        push(s, Some(s), control);
    }
    for s in all.iter().filter(|s| s.kind == "Control").filter(ours) {
        if !paired.contains(&s.path) {
            push(s, None, Some(s));
        }
    }
    (fans, paths)
}

/// A path as part of an address.
fn escaped(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' => {
                char::from(b).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = r#"{"id":0,"Text":"Sensor","Children":[{"id":1,"Text":"PC","Children":[
      {"id":2,"Text":"Gigabyte X870E AORUS PRO ICE","HardwareId":"/motherboard","Children":[
        {"id":3,"Text":"ITE IT8696E","HardwareId":"/lpc/it8696e/0","Children":[
          {"id":4,"Text":"Temperatures","Children":[
            {"Text":"VRM MOS","SensorId":"/lpc/it8696e/0/temperature/4","Type":"Temperature","Value":"52,0 °C","Children":[]}]},
          {"id":5,"Text":"Fans","Children":[
            {"Text":"CPU Fan","SensorId":"/lpc/it8696e/0/fan/0","Type":"Fan","RawValue":1011.6,"Value":"1012 RPM","Children":[]},
            {"Text":"System Fan #1","SensorId":"/lpc/it8696e/0/fan/1","Type":"Fan","Value":"640 RPM","Children":[]},
            {"Text":"Odd Fan","SensorId":"/lpc/it8696e/0/fan/9","Type":"Fan","Value":"-","Children":[]}]},
          {"id":6,"Text":"Controls","Children":[
            {"Text":"CPU Fan","SensorId":"/lpc/it8696e/0/control/0","Type":"Control","RawValue":45.1,"Children":[]},
            {"Text":"System Fan #1","SensorId":"/lpc/it8696e/0/control/1","Type":"Control","RawValue":null,"Children":[]},
            {"Text":"Pump","SensorId":"/lpc/it8696e/0/control/4","Type":"Control","RawValue":80,"Children":[]}]}]}]},
      {"id":7,"Text":"AMD Ryzen 7 9800X3D","HardwareId":"/amdcpu/0","Children":[
        {"Text":"Core (Tctl/Tdie)","SensorId":"/amdcpu/0/temperature/2","Type":"Temperature","RawValue":61.5,"Children":[]}]},
      {"id":8,"Text":"NVIDIA GeForce RTX 4090","HardwareId":"/gpu-nvidia/0","Children":[
        {"Text":"GPU Fan 1","SensorId":"/gpu-nvidia/0/fan/1","Type":"Fan","RawValue":900,"Children":[]},
        {"Text":"GPU Core","SensorId":"/gpu-nvidia/0/temperature/0","Type":"Temperature","RawValue":40,"Children":[]}]}
    ]}]}"#;

    fn tree() -> Vec<Sensor> {
        let mut out = Vec::new();
        walk(&Json::parse(TREE).unwrap(), "", &mut out);
        out
    }

    #[test]
    fn reads_the_tree() {
        let all = tree();
        let (fans, paths) = pair(&all, true);
        let m = Monitor {
            fans,
            paths,
            without_nvidia: true,
        };
        let names: Vec<(&str, bool)> = m
            .fans
            .iter()
            .map(|f| (f.name.as_str(), f.can == Can::Yes))
            .collect();
        assert_eq!(
            names,
            [
                ("CPU Fan", true),
                ("System Fan #1", true),
                ("Odd Fan", false),
                ("Pump", true)
            ]
        );
        assert_eq!(m.fans[0].id, "lhm-lpc-it8696e-0-fan-0");
        assert_eq!(m.fans[3].floor, 60);
        let r = m.reading(&all);
        assert_eq!((r.fans[0].rpm, r.fans[0].percent), (Some(1012), Some(45)));
        assert_eq!((r.fans[1].rpm, r.fans[1].percent), (Some(640), None));
        assert_eq!((r.fans[2].rpm, r.fans[2].percent), (None, None));
        assert_eq!((r.fans[3].rpm, r.fans[3].percent), (None, Some(80)));
        assert_eq!(r.temps.len(), 2);
        assert_eq!(
            (r.temps[0].value, r.temps[0].limit),
            (Some(52.0), Some(110.0))
        );
        assert_eq!(
            (r.temps[1].value, r.temps[1].limit),
            (Some(61.5), Some(94.0))
        );
        assert_eq!(r.temps[1].name, "Core (Tctl/Tdie) (AMD Ryzen 7 9800X3D)");
        assert_eq!(pair(&all, false).0.len(), 5);
    }

    #[test]
    fn addresses() {
        assert_eq!(control_of("/lpc/x/0/fan/3").unwrap(), "/lpc/x/0/control/3");
        assert_eq!(control_of("/lpc/x/0/temperature/3"), None);
        assert_eq!(escaped("/lpc/a b&c=1"), "/lpc/a%20b%26c%3D1");
    }
}
