//! Razer devices through the Chroma SDK's local REST service, which Razer Synapse brings:
//! <https://assets.razerzone.com/dev_portal/REST/html/index.html>
//!
//! The service does not say which devices there are, so all of them are one here.

use std::time::Duration;

use super::{Lights, Result};
use crate::json::Json;
use crate::{Info, Kind, Rgb, http};

/// Razer's USB vendor id.
pub const VENDOR: u16 = 0x1532;
pub const PORT: u16 = 54235;
const PATH: &str = "/razer/chromasdk";
/// "If no activity is detected within 15 seconds, the session ends."
const KEEP: Duration = Duration::from_secs(5);

const APP: &str = r#"{"title":"CrowShell","description":"CrowShell lighting","author":{"name":"CrowShell","contact":"CrowShell"},"device_supported":["keyboard","mouse","headset","mousepad","keypad","chromalink"],"category":"application"}"#;
const DEVICES: [&str; 6] = [
    "keyboard",
    "mouse",
    "headset",
    "mousepad",
    "keypad",
    "chromalink",
];

struct Razer {
    info: Info,
    /// Port and path of the session, once there is one.
    session: Option<(u16, String)>,
}

pub fn find() -> Vec<Box<dyn Lights>> {
    if http::request(PORT, "GET", PATH, "").is_err() {
        return Vec::new();
    }
    vec![Box::new(Razer {
        info: Info {
            id: "razer".into(),
            name: "Razer devices".into(),
            kind: Kind::Keyboard,
            lights: vec![0.0],
            via: "Razer Chroma",
            note: "All Razer devices together".into(),
            windows_too: false,
            consent: false,
        },
        session: None,
    })]
}

/// Port and path of `http://localhost:54236/chromasdk`.
fn session(answer: &str) -> Option<(u16, String)> {
    let j = Json::parse(answer)?;
    let uri = j.get("uri")?.text()?;
    let rest = uri.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/')?;
    let (name, port) = host.split_once(':')?;
    let local = matches!(name, "localhost" | "127.0.0.1");
    local.then_some((port.parse().ok()?, format!("/{path}")))
}

/// Red in the lowest byte.
fn effect(c: Rgb) -> String {
    let v = u32::from_le_bytes([c.0, c.1, c.2, 0]);
    format!("{{\"effect\":\"CHROMA_STATIC\",\"param\":{{\"color\":{v}}}}}")
}

impl Lights for Razer {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if self.session.is_none() {
            let a = http::request(PORT, "POST", PATH, APP)?;
            self.session = session(&a);
        }
        let (port, path) = self.session.as_ref().ok_or("Razer Chroma said no")?;
        let body = effect(colors.first().copied().unwrap_or_default());
        // Kinds of devices that aren't there may be refused; one that works is enough.
        let mut result = Err(String::new());
        for d in DEVICES {
            let r = http::request(*port, "PUT", &format!("{path}/{d}"), &body);
            if result.is_err() {
                result = r;
            }
        }
        if result.is_err() {
            self.session = None;
        }
        result.map(|_| ())
    }

    fn release(&mut self) -> Result<()> {
        match self.session.take() {
            Some((port, path)) => http::request(port, "DELETE", &path, "").map(|_| ()),
            None => Ok(()),
        }
    }

    fn frame(&self) -> Option<Duration> {
        Some(Duration::from_millis(125))
    }

    fn keep_every(&self) -> Option<Duration> {
        Some(KEEP)
    }

    fn keep(&mut self) -> Result<()> {
        match &self.session {
            Some((port, path)) => {
                http::request(*port, "PUT", &format!("{path}/heartbeat"), "").map(|_| ())
            }
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions() {
        assert_eq!(
            session(r#"{"sessionid":54851,"uri":"http://localhost:54851/chromasdk"}"#),
            Some((54851, "/chromasdk".into()))
        );
        // Nowhere but here.
        assert_eq!(session(r#"{"uri":"http://example.com:80/x"}"#), None);
        assert_eq!(session("{}"), None);
    }

    #[test]
    fn bodies() {
        let e = effect(Rgb(255, 1, 0));
        assert_eq!(e, r#"{"effect":"CHROMA_STATIC","param":{"color":511}}"#);
        assert!(Json::parse(APP).is_some());
    }
}
