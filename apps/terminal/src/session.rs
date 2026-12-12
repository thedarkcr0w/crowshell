//! The tabs that were open, written down to be opened again:
//! `%LOCALAPPDATA%\CrowShell\terminal-tabs`. A line for each thing: the active tab, then for
//! each tab itself, its splits and its panes, from the outermost split in.

use std::path::PathBuf;

use crow_config::terminal::{color, color_text};

use crate::vt::Rgb;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Session {
    pub active: usize,
    pub tabs: Vec<Tab>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Tab {
    pub name: Option<String>,
    pub color: Option<Rgb>,
    pub root: Node,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    Pane {
        profile: String,
        /// When it runs something else than its profile.
        command: String,
        folder: String,
    },
    Split {
        beside: bool,
        share: f32,
        parts: Box<[Node; 2]>,
    },
}

/// A text in a line with tabs between things.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl Node {
    /// The folders its panes start in.
    pub fn folders(&self, out: &mut Vec<String>) {
        match self {
            Node::Pane { folder, .. } => out.push(folder.clone()),
            Node::Split { parts, .. } => parts.iter().for_each(|p| p.folders(out)),
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Node::Pane {
                profile,
                command,
                folder,
            } => {
                let [p, c, f] = [profile, command, folder].map(|s| one_line(s));
                out.push_str(&format!("pane\t{p}\t{c}\t{f}\n"));
            }
            Node::Split {
                beside,
                share,
                parts,
            } => {
                let how = if *beside { "beside" } else { "below" };
                out.push_str(&format!("split\t{how}\t{share:.3}\n"));
                for p in parts.iter() {
                    p.write(out);
                }
            }
        }
    }

    fn read<'a>(lines: &mut impl Iterator<Item = &'a str>, depth: usize) -> Option<Self> {
        let parts: Vec<&str> = lines.next()?.split('\t').collect();
        match parts[..] {
            ["pane", profile, command, folder] => Some(Node::Pane {
                profile: profile.into(),
                command: command.into(),
                folder: folder.into(),
            }),
            ["split", how, share] if depth < 8 => {
                let share: f32 = share.parse().ok()?;
                Some(Node::Split {
                    beside: how == "beside",
                    share: if share.is_finite() {
                        share.clamp(0.1, 0.9)
                    } else {
                        0.5
                    },
                    parts: Box::new([Node::read(lines, depth + 1)?, Node::read(lines, depth + 1)?]),
                })
            }
            _ => None,
        }
    }
}

impl Session {
    pub fn to_text(&self) -> String {
        let mut s = format!("active\t{}\n", self.active);
        for t in &self.tabs {
            let name = one_line(t.name.as_deref().unwrap_or(""));
            let color = t.color.map(color_text).unwrap_or_default();
            s.push_str(&format!("tab\t{name}\t{color}\n"));
            t.root.write(&mut s);
        }
        s
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let mut lines = text.lines();
        while let Some(l) = lines.next() {
            let parts: Vec<&str> = l.split('\t').collect();
            match parts[..] {
                ["active", n] => s.active = n.parse().unwrap_or(0),
                ["tab", name, c] => {
                    let Some(root) = Node::read(&mut lines, 0) else {
                        continue;
                    };
                    s.tabs.push(Tab {
                        name: (!name.is_empty()).then(|| name.into()),
                        color: color(c),
                        root,
                    });
                }
                _ => {}
            }
        }
        s
    }

    fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("terminal-tabs"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = Self::path() {
            let _ = crow_win32::saving::whole_with(&p, self.to_text().as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_come_back_as_they_were() {
        let pane = |p: &str| Node::Pane {
            profile: p.into(),
            command: String::new(),
            folder: r"C:\a b".into(),
        };
        let s = Session {
            active: 1,
            tabs: vec![
                Tab {
                    name: None,
                    color: None,
                    root: pane("cmd"),
                },
                Tab {
                    name: Some("Mine".into()),
                    color: Some((1, 2, 3)),
                    root: Node::Split {
                        beside: true,
                        share: 0.25,
                        parts: Box::new([
                            pane("a"),
                            Node::Split {
                                beside: false,
                                share: 0.5,
                                parts: Box::new([pane("b"), pane("c")]),
                            },
                        ]),
                    },
                },
            ],
        };
        assert_eq!(Session::parse(&s.to_text()), s);
        // What is broken is left out.
        let odd = "active\tx\ntab\t\t\nsplit\tbeside\tNaN\npane\ta\t\t\npane\tb\t\t\n\
                   tab\tx\t\nsplit\tbeside\t0.5\npane\ta\t\t\n";
        let s = Session::parse(odd);
        assert_eq!((s.active, s.tabs.len()), (0, 1));
        assert_eq!(Session::parse("").tabs.len(), 0);
    }
}
