//! Fonts of this user: adding and removing them, which needs no administrator. They are in
//! `%LOCALAPPDATA%\Microsoft\Windows\Fonts` and in the user's list of fonts, where Windows
//! itself puts what is installed "for me".
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/gdi/font-installation-and-deletion>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-addfontresourcew>
//! - <https://learn.microsoft.com/en-us/windows/win32/gdi/wm-fontchange>
//! - <https://learn.microsoft.com/en-us/typography/opentype/spec/name>

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_INVALIDARG, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SendNotifyMessageW, WM_FONTCHANGE};
use windows::core::PCWSTR;

use crate::registry::{self, Key, Kind, Root, Value};

/// The files fonts come in.
pub const FILES: &str = "*.ttf;*.otf;*.ttc;*.otc";

/// A font file this user added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFont {
    /// Its name in the list.
    pub value: String,
    pub file: PathBuf,
    /// The families in it.
    pub families: Vec<String>,
}

fn list_key() -> Key {
    let path = r"Software\Microsoft\Windows NT\CurrentVersion\Fonts";
    Key::new(Root::CurrentUser, path)
}

fn folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"))
}

/// The fonts this user added.
pub fn of_user() -> Vec<UserFont> {
    let values = registry::values(&list_key()).unwrap_or_default();
    let font = |v: Value| {
        let file = PathBuf::from(v.text());
        let data = std::fs::read(&file).ok()?;
        Some(UserFont {
            families: families(&data),
            value: v.name,
            file,
        })
    };
    values.into_iter().filter_map(font).collect()
}

fn announce() {
    // SAFETY: no pointers are passed; returns at once.
    let _ = unsafe { SendNotifyMessageW(HWND_BROADCAST, WM_FONTCHANGE, WPARAM(0), LPARAM(0)) };
}

fn io(e: std::io::Error) -> crate::Error {
    crate::Error::from(e)
}

/// Adds a font for this user: its family's name. Worker threads only: files are copied.
pub fn add(file: &Path) -> crate::Result<String> {
    let not_a_font = || crate::Error::new(E_INVALIDARG, "It isn't a font file");
    let data = std::fs::read(file).map_err(io)?;
    let names = full_names(&data);
    let name = file.file_name().ok_or_else(not_a_font)?;
    if names.is_empty() {
        return Err(not_a_font());
    }
    let dir = folder().ok_or_else(crate::Error::empty)?;
    std::fs::create_dir_all(&dir).map_err(io)?;
    let mut to = dir.join(name);
    let mut n = 1;
    // Another font's file of that name stays.
    while to.exists() && std::fs::read(&to).ok().as_deref() != Some(&data) {
        n += 1;
        let stem = file.file_stem().unwrap_or(name).to_string_lossy();
        let ext = file.extension().unwrap_or_default().to_string_lossy();
        to = dir.join(format!("{stem} ({n}).{ext}"));
    }
    if !to.exists() {
        std::fs::write(&to, &data).map_err(io)?;
    }
    let wide = crate::wide(&to.to_string_lossy());
    // SAFETY: a NUL-terminated path that outlives the call.
    if unsafe { AddFontResourceW(PCWSTR(wide.as_ptr())) } == 0 {
        let _ = std::fs::remove_file(&to);
        return Err(not_a_font());
    }
    let mut data_of_value: Vec<u8> = Vec::new();
    for u in &wide {
        data_of_value.extend(u.to_le_bytes());
    }
    registry::create_key(&list_key())?;
    registry::set(
        &list_key(),
        &Value {
            name: format!("{} (TrueType)", names.join(" & ")),
            kind: Kind::Text,
            data: data_of_value,
        },
    )?;
    announce();
    Ok(families(&data).into_iter().next().unwrap_or_default())
}

/// Takes a font of this user's away. Its file goes to the Recycle Bin, or stays when a
/// program still uses it.
pub fn remove(font: &UserFont) -> crate::Result<()> {
    let wide = crate::wide(&font.file.to_string_lossy());
    // It is loaded once for each time it was added.
    for _ in 0..8 {
        // SAFETY: a NUL-terminated path that outlives the call.
        if !unsafe { RemoveFontResourceW(PCWSTR(wide.as_ptr())) }.as_bool() {
            break;
        }
    }
    registry::delete_value(&list_key(), &font.value)?;
    announce();
    if folder().is_some_and(|f| font.file.starts_with(f)) {
        let _ = crate::filesapp::recycle(std::slice::from_ref(&font.file));
    }
    Ok(())
}

// --- What a font file says it is (pure) -------------------------------------------------------

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
    ])))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16_at(b, at)? << 16 | u16_at(b, at + 2)?)
}

/// Where the fonts of a file begin: one, or those of a collection.
fn starts(b: &[u8]) -> Vec<usize> {
    if b.get(..4) == Some(b"ttcf") {
        let n = u32_at(b, 8).unwrap_or(0).min(64);
        return (0..n).filter_map(|i| u32_at(b, 12 + 4 * i)).collect();
    }
    vec![0]
}

/// Name `id` of the font at `start`: the English one, else Windows' first.
fn name(b: &[u8], start: usize, id: usize) -> Option<String> {
    let tables = u16_at(b, start + 4)?;
    let table = (0..tables)
        .map(|i| start + 12 + 16 * i)
        .find(|&t| b.get(t..t + 4) == Some(b"name"))?;
    let at = u32_at(b, table + 8)?;
    let (count, strings) = (u16_at(b, at + 2)?, at + u16_at(b, at + 4)?);
    let mut found = None;
    for r in (0..count).map(|i| at + 6 + 12 * i) {
        let (platform, language) = (u16_at(b, r)?, u16_at(b, r + 4)?);
        if platform != 3 || u16_at(b, r + 6)? != id {
            continue;
        }
        let (len, from) = (u16_at(b, r + 8)?, strings + u16_at(b, r + 10)?);
        let units: Vec<u16> = b
            .get(from..from + len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        let text = String::from_utf16_lossy(&units);
        if language == 0x409 {
            return Some(text);
        }
        found.get_or_insert(text);
    }
    found
}

fn distinct(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for n in names.filter(|n| !n.trim().is_empty()) {
        if !v.contains(&n) {
            v.push(n);
        }
    }
    v
}

/// The families of a font file, as programs list them (both names where there are two).
fn families(b: &[u8]) -> Vec<String> {
    let starts = starts(b);
    let both = |s: &usize| [16, 1].map(|id| name(b, *s, id));
    distinct(starts.iter().flat_map(both).flatten())
}

fn full_names(b: &[u8]) -> Vec<String> {
    distinct(starts(b).into_iter().filter_map(|s| name(b, s, 4)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font file with nothing but names.
    fn made(names: &[(u16, u16, &str)]) -> Vec<u8> {
        let mut records = Vec::new();
        let mut strings = Vec::new();
        for (id, language, text) in names {
            let t: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let fields = [3, 1, *language, *id, t.len() as u16, strings.len() as u16];
            records.extend(fields.iter().flat_map(|f| f.to_be_bytes()));
            strings.extend(t);
        }
        let mut b = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        b.extend(b"name");
        let header = [0u32, 28, 0];
        b.extend(header.iter().flat_map(|f| f.to_be_bytes()));
        let after = 6 + records.len() as u16;
        b.extend(
            [0, names.len() as u16, after]
                .iter()
                .flat_map(|f| f.to_be_bytes()),
        );
        b.extend(records);
        b.extend(strings);
        b
    }

    #[test]
    fn reads_the_names() {
        let b = made(&[
            (1, 0x407, "Krähe Dünn"),
            (1, 0x409, "Crow Light"),
            (16, 0x409, "Crow"),
            (4, 0x407, "Krähe"),
        ]);
        assert_eq!(families(&b), ["Crow", "Crow Light"]);
        assert_eq!(full_names(&b), ["Krähe"]);
    }

    #[test]
    fn what_is_no_font_has_no_names() {
        for b in [&b""[..], b"MZ", b"ttcf\0\0\0\0\xff\xff\xff\xff", &[0; 64]] {
            assert!(full_names(b).is_empty());
        }
        // Cut off anywhere, it is not read past its end.
        let b = made(&[(4, 0x409, "Crow Light")]);
        for n in 0..b.len() {
            let _ = full_names(&b[..n]);
        }
    }
}
