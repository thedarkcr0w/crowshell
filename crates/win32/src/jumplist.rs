//! What an app put on its jump list ("New private window", its own categories), from the file
//! Windows keeps of it: `%APPDATA%\Microsoft\Windows\Recent\CustomDestinations\<id>
//! .customDestinations-ms`, where the id is a CRC-64 of the app's AppUserModelID.
//!
//! The file's format is not documented by Microsoft but well known from forensics (a header,
//! then each entry as the class id and the stream of a shell link). Windows' own
//! `IPersistStream::Load` reads the links; the few numbers around them are checked against the
//! file's size, and whatever is not as expected ends the list there. Nothing is written.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-icustomdestinationlist>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-ipersiststream-load>
//!
//! Reads the disk and needs a COM apartment: on a worker.

use std::path::PathBuf;

use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_IsDestListSeparator, PKEY_Title};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToBoolean, PropVariantToStringAlloc,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistStream, IStream, STREAM_SEEK_CUR,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHCreateMemStream, SHLoadIndirectString, SLGP_RAWPATH, ShellLink,
};
use windows::core::{Interface, PCWSTR};

/// One thing to click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub title: String,
    pub program: String,
    pub args: String,
    /// The file its picture is in, and which one; an empty file is the program's own.
    pub icon: (String, i32),
}

/// A category of the list, or the tasks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// Empty for the tasks.
    pub name: String,
    pub links: Vec<Link>,
}

/// A larger file is none of these.
const MAX_FILE: u64 = 4 << 20;
const MAX_GROUPS: u32 = 16;
/// Of a category, so many are shown.
const MAX_LINKS: usize = 12;
const FOOTER: u32 = 0xBABF_FBAB;
/// The class of a shell link, as it stands in the file.
const SHELL_LINK: [u8; 16] = [
    0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
];

/// The name of an app's file, without its extension.
fn file_id(app_id: &str) -> String {
    let mut crc = u64::MAX;
    for unit in app_id.to_uppercase().encode_utf16() {
        for byte in unit.to_le_bytes() {
            crc ^= u64::from(byte);
            for _ in 0..8 {
                let odd = crc & 1 != 0;
                crc >>= 1;
                if odd {
                    crc ^= 0x92C6_4265_D321_39A4;
                }
            }
        }
    }
    format!("{crc:x}")
}

fn path(app_id: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?)
        .join(r"Microsoft\Windows\Recent\CustomDestinations");
    Some(dir.join(format!("{}.customDestinations-ms", file_id(app_id))))
}

/// The jump list of the app with this id; empty when it has none.
pub fn of_app(app_id: &str) -> Vec<Group> {
    let Some(p) = path(app_id) else {
        return Vec::new();
    };
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX_FILE) {
        return Vec::new();
    }
    let data = std::fs::read(&p).unwrap_or_default();
    parse(&data, read_link)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.data.get(self.at..end)?;
        self.at = end;
        Some(s)
    }

    fn u32(&mut self) -> Option<u32> {
        let s = self.take(4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u16(&mut self) -> Option<u16> {
        let s = self.take(2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
}

/// Reads a link that starts where the bytes do: it (`None`: nothing to show), and how long
/// it is. An error ends the list.
type ReadLink = fn(&[u8]) -> Result<(Option<Link>, usize), ()>;

/// The groups of a file, as many as can be read.
fn parse(data: &[u8], read_link: ReadLink) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut r = Reader { data, at: 0 };
    let head = (r.u32(), r.u32(), r.u32());
    let (Some(2), Some(n), Some(_)) = head else {
        return groups;
    };
    for _ in 0..n.min(MAX_GROUPS) {
        let Some((group, whole)) = parse_group(&mut r, read_link) else {
            break;
        };
        if let Some(g) = group.filter(|g| !g.links.is_empty()) {
            groups.push(g);
        }
        if !whole {
            break;
        }
    }
    // The tasks are the last, as Windows shows them.
    groups.sort_by_key(|g| g.name.is_empty());
    groups
}

/// A group, and whether what follows it can be read.
fn parse_group(r: &mut Reader<'_>, read_link: ReadLink) -> Option<(Option<Group>, bool)> {
    let name = match r.u32()? {
        // A category with a name.
        0 => {
            let n = usize::from(r.u16()?);
            let units: Vec<u16> = r
                .take(n * 2)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            let name = expand(&String::from_utf16_lossy(&units));
            // The tasks have none, so a category without one is left out.
            if name.is_empty() { " ".into() } else { name }
        }
        // Windows' own (recent or frequent files): the dock has them already.
        1 => {
            r.u32()?;
            return Some((None, r.u32()? == FOOTER));
        }
        2 => String::new(),
        _ => return None,
    };
    let count = r.u32()?;
    let mut links = Vec::new();
    for _ in 0..count {
        // Another kind of entry (a file), or the end.
        if r.take(16)? != SHELL_LINK.as_slice() {
            return Some((Some(Group { name, links }), false));
        }
        let Ok((link, long)) = read_link(r.data.get(r.at..)?) else {
            return Some((Some(Group { name, links }), false));
        };
        r.take(long)?;
        if let Some(l) = link.filter(|_| links.len() < MAX_LINKS) {
            links.push(l);
        }
    }
    let whole = r.u32() == Some(FOOTER);
    Some((Some(Group { name, links }), whole))
}

/// "@shell32.dll,-123" is a text in that file.
fn expand(s: &str) -> String {
    if !s.starts_with('@') {
        return s.to_string();
    }
    let w = crate::wide(s);
    let mut buf = [0u16; 512];
    // SAFETY: a NUL-terminated string and a buffer whose size travels with it.
    if unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None) }.is_err() {
        return String::new();
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n])
}

fn text(get: impl FnOnce(&mut [u16]) -> crate::Result<()>) -> String {
    let mut buf = vec![0u16; 4096];
    if get(&mut buf).is_err() {
        return String::new();
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n])
}

fn read_link(data: &[u8]) -> Result<(Option<Link>, usize), ()> {
    // SAFETY: COM is initialized on this thread; the stream has a copy of the bytes; every
    // buffer is passed with its length; the property values are cleared, the string freed.
    unsafe {
        let stream: IStream = SHCreateMemStream(Some(data)).ok_or(())?;
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|_| ())?;
        let load: IPersistStream = link.cast().map_err(|_| ())?;
        load.Load(&stream).map_err(|_| ())?;
        let mut end = 0u64;
        stream
            .Seek(0, STREAM_SEEK_CUR, Some(&mut end))
            .map_err(|_| ())?;
        // A link of no length would be read for ever.
        let end = usize::try_from(end).map_err(|_| ())?;
        if end == 0 || end > data.len() {
            return Err(());
        }
        let (mut title, mut separator) = (String::new(), false);
        if let Ok(store) = link.cast::<IPropertyStore>() {
            if let Ok(mut v) = store.GetValue(&PKEY_Title) {
                if let Ok(p) = PropVariantToStringAlloc(&v) {
                    title = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
                }
                let _ = PropVariantClear(&mut v);
            }
            if let Ok(mut v) = store.GetValue(&PKEY_AppUserModel_IsDestListSeparator) {
                separator = PropVariantToBoolean(&v).is_ok_and(|b| b.as_bool());
                let _ = PropVariantClear(&mut v);
            }
        }
        let mut index = 0;
        let l = Link {
            title: expand(title.trim()),
            program: crate::startup::expand_env(&text(|b| {
                link.GetPath(b, core::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            })),
            args: text(|b| link.GetArguments(b)),
            icon: (
                crate::startup::expand_env(&text(|b| link.GetIconLocation(b, &mut index))),
                index,
            ),
        };
        // What has no program (a Store app's page) cannot be started by one.
        let shows = !separator && !l.title.is_empty() && !l.program.is_empty();
        Ok((shows.then_some(l), end))
    }
}

/// The picture of a link, `px` pixels square.
pub fn picture(l: &Link, px: u32) -> Option<crate::icon::Icon> {
    let (file, at) = &l.icon;
    let own = (!file.is_empty())
        .then(|| crate::icon::resource(file, *at, px))
        .flatten();
    own.or_else(|| crate::icon::file_icon_sized(&l.program, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_by_the_app() {
        // Known from forensics.
        assert_eq!(file_id("Microsoft.Windows.Explorer"), "f01b4d95cf55d32a");
        assert_eq!(file_id("chrome"), "5d696d521de238c3");
    }

    /// Of four bytes: a title's letter, and the rest of nothing.
    fn four(data: &[u8]) -> Result<(Option<Link>, usize), ()> {
        match data.first() {
            None | Some(0) => Err(()),
            Some(c) => Ok((
                (*c != b'-').then(|| Link {
                    title: char::from(*c).to_string(),
                    program: "p".into(),
                    args: String::new(),
                    icon: Default::default(),
                }),
                4,
            )),
        }
    }

    fn link(c: u8) -> Vec<u8> {
        let mut v = SHELL_LINK.to_vec();
        v.extend([c, 9, 9, 9]);
        v
    }

    fn u32s(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    #[test]
    fn tasks_come_after_the_categories() {
        let mut f = u32s(&[2, 3, 0, 2, 3]);
        f.extend([link(b'n'), link(b'-'), link(b'p')].concat());
        f.extend(u32s(&[FOOTER, 1, 2, FOOTER, 0]));
        f.extend(3u16.to_le_bytes());
        f.extend("Top".encode_utf16().flat_map(u16::to_le_bytes));
        f.extend(u32s(&[1]));
        f.extend(link(b't'));
        f.extend(u32s(&[FOOTER]));
        let g = parse(&f, four);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].name.as_str(), g[0].links.len()), ("Top", 1));
        assert_eq!((g[1].name.as_str(), g[1].links.len()), ("", 2));
        // Cut anywhere, it neither panics nor makes anything up.
        for n in 0..f.len() {
            let g = parse(&f[..n], four);
            assert!(g.iter().all(|g| g.links.len() <= 2));
        }
    }

    #[test]
    fn nonsense_is_no_list() {
        assert!(parse(&[], four).is_empty());
        assert!(parse(&[0xFF; 4096], four).is_empty());
        let mut f = u32s(&[2, 1, 0, 2, u32::MAX]);
        f.extend(link(b'a'));
        f.extend(vec![7; 64]);
        assert_eq!(parse(&f, four)[0].links.len(), 1);
    }

    /// Reads only: how many lists of this PC can be read, not what is on them.
    #[test]
    #[ignore = "reads this machine's jump lists"]
    fn reads_the_lists_of_this_pc() {
        let _com = crate::com::init_sta().unwrap();
        let dir = path("x").unwrap().parent().unwrap().to_path_buf();
        let (mut files, mut lists, mut links, mut titled) = (0, 0, 0, 0);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let Ok(data) = std::fs::read(e.path()) else {
                continue;
            };
            files += 1;
            let g = parse(&data, read_link);
            lists += usize::from(!g.is_empty());
            links += g.iter().map(|g| g.links.len()).sum::<usize>();
            titled += g.iter().filter(|g| !g.name.is_empty()).count();
        }
        println!("{files} files, {lists} lists with {links} links; {titled} categories");
        for id in ["Microsoft.VisualStudioCode", "Brave", "MSEdge"] {
            let titles = of_app(id);
            let names = titles.iter().flat_map(|g| &g.links).map(|l| l.title.len());
            println!("{id}: {:?}", names.collect::<Vec<_>>());
        }
    }

    /// Whatever is in such a file.
    #[test]
    fn damaged_lists_do_no_harm() {
        let mut f = u32s(&[2, 2, 0, 2, 2]);
        f.extend([link(b'n'), link(b'-')].concat());
        f.extend(u32s(&[FOOTER, 0]));
        f.extend(3u16.to_le_bytes());
        f.extend("Top".encode_utf16().flat_map(u16::to_le_bytes));
        f.extend(u32s(&[1]));
        f.extend(link(b't'));
        f.extend(u32s(&[FOOTER]));
        crate::fuzz::feed(800, &[&f], |b| drop(parse(b, four)));
    }
}
