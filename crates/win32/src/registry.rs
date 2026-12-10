//! The registry, for people: keys and values, changing them, searching, and exporting to a
//! .reg file.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regenumkeyexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regenumvaluew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regsetvalueexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regdeletetreew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regrenamekey>
//! - <https://learn.microsoft.com/en-us/windows/win32/sysinfo/registry-value-types>

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_CONFIG, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    HKEY_USERS, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_BINARY, REG_DWORD, REG_DWORD_BIG_ENDIAN,
    REG_EXPAND_SZ, REG_LINK, REG_MULTI_SZ, REG_OPTION_NON_VOLATILE, REG_OPTION_OPEN_LINK,
    REG_QWORD, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW,
    RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegQueryValueExW, RegRenameKey, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Root {
    ClassesRoot,
    CurrentUser,
    LocalMachine,
    Users,
    CurrentConfig,
}

impl Root {
    pub const ALL: [Root; 5] = [
        Root::ClassesRoot,
        Root::CurrentUser,
        Root::LocalMachine,
        Root::Users,
        Root::CurrentConfig,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Root::ClassesRoot => "HKEY_CLASSES_ROOT",
            Root::CurrentUser => "HKEY_CURRENT_USER",
            Root::LocalMachine => "HKEY_LOCAL_MACHINE",
            Root::Users => "HKEY_USERS",
            Root::CurrentConfig => "HKEY_CURRENT_CONFIG",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Root::ClassesRoot => "HKCR",
            Root::CurrentUser => "HKCU",
            Root::LocalMachine => "HKLM",
            Root::Users => "HKU",
            Root::CurrentConfig => "HKCC",
        }
    }

    fn raw(self) -> HKEY {
        match self {
            Root::ClassesRoot => HKEY_CLASSES_ROOT,
            Root::CurrentUser => HKEY_CURRENT_USER,
            Root::LocalMachine => HKEY_LOCAL_MACHINE,
            Root::Users => HKEY_USERS,
            Root::CurrentConfig => HKEY_CURRENT_CONFIG,
        }
    }
}

/// A key: a root, and the path below it without backslashes at its ends.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub root: Root,
    pub path: String,
}

impl Key {
    pub fn new(root: Root, path: &str) -> Self {
        Self {
            root,
            path: path.trim_matches('\\').to_string(),
        }
    }

    /// Reads "HKLM\Software", "Computer\HKEY_CURRENT_USER\..." and the like, also with
    /// quotes, brackets and slashes around and in it.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_matches(['"', '[', ']']);
        // A slash may be in a key's name: it only parts them where nothing else does.
        Self::parted(s).or_else(|| Self::parted(&s.replace('/', "\\")))
    }

    fn parted(s: &str) -> Option<Self> {
        let s = s.trim_matches('\\');
        let first = s.split('\\').next()?;
        let rest = s[first.len()..].trim_matches('\\');
        if first.eq_ignore_ascii_case("computer") {
            return Self::parted(rest);
        }
        let first = first.trim_end_matches(':'); // PowerShell's HKLM:\
        let root = Root::ALL.into_iter().find(|r| {
            first.eq_ignore_ascii_case(r.name()) || first.eq_ignore_ascii_case(r.short())
        })?;
        // Doubled backslashes are how programmers write them.
        let path: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty()).collect();
        Some(Self::new(root, &path.join("\\")))
    }

    /// The last part of the path.
    pub fn name(&self) -> &str {
        match self.path.rsplit('\\').next() {
            Some(n) if !n.is_empty() => n,
            _ => self.root.name(),
        }
    }

    pub fn parent(&self) -> Option<Self> {
        if self.path.is_empty() {
            return None;
        }
        let up = self.path.rsplit_once('\\').map_or("", |p| p.0);
        Some(Self::new(self.root, up))
    }

    pub fn child(&self, name: &str) -> Self {
        Self::new(self.root, &format!("{}\\{name}", self.path))
    }

    /// The root and the keys directly below it are Windows' own.
    pub fn essential(&self) -> bool {
        let depth = self.path.split('\\').filter(|p| !p.is_empty()).count();
        match self.root {
            Root::LocalMachine | Root::Users | Root::CurrentConfig | Root::CurrentUser => {
                depth <= 1
            }
            Root::ClassesRoot => depth == 0,
        }
    }
}

impl core::fmt::Display for Key {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.root.name())?;
        if !self.path.is_empty() {
            write!(f, "\\{}", self.path)?;
        }
        Ok(())
    }
}

/// What a value holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    /// Text with variables such as %Path%.
    Expand,
    /// Several texts.
    List,
    Number,
    BigNumber,
    Binary,
    /// Another of Windows' kinds, shown as bytes.
    Other(u32),
}

impl Kind {
    /// The kinds a new value can be of.
    pub const NEW: [Kind; 6] = [
        Kind::Text,
        Kind::Expand,
        Kind::List,
        Kind::Number,
        Kind::BigNumber,
        Kind::Binary,
    ];

    fn of(t: u32) -> Self {
        match REG_VALUE_TYPE(t) {
            k if k == REG_SZ => Kind::Text,
            k if k == REG_EXPAND_SZ => Kind::Expand,
            k if k == REG_MULTI_SZ => Kind::List,
            k if k == REG_DWORD => Kind::Number,
            k if k == REG_QWORD => Kind::BigNumber,
            k if k == REG_BINARY => Kind::Binary,
            _ => Kind::Other(t),
        }
    }

    fn raw(self) -> u32 {
        match self {
            Kind::Text => REG_SZ.0,
            Kind::Expand => REG_EXPAND_SZ.0,
            Kind::List => REG_MULTI_SZ.0,
            Kind::Number => REG_DWORD.0,
            Kind::BigNumber => REG_QWORD.0,
            Kind::Binary => REG_BINARY.0,
            Kind::Other(t) => t,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Text => "Text",
            Kind::Expand => "Text with variables",
            Kind::List => "List of texts",
            Kind::Number => "Number",
            Kind::BigNumber => "Big number",
            Kind::Binary => "Bytes",
            Kind::Other(0) => "Nothing",
            Kind::Other(_) => "Other",
        }
    }

    /// Windows' name for it.
    pub fn windows_name(self) -> String {
        match self {
            Kind::Text => "REG_SZ".into(),
            Kind::Expand => "REG_EXPAND_SZ".into(),
            Kind::List => "REG_MULTI_SZ".into(),
            Kind::Number => "REG_DWORD".into(),
            Kind::BigNumber => "REG_QWORD".into(),
            Kind::Binary => "REG_BINARY".into(),
            Kind::Other(0) => "REG_NONE".into(),
            Kind::Other(t) if t == REG_DWORD_BIG_ENDIAN.0 => "REG_DWORD_BIG_ENDIAN".into(),
            Kind::Other(t) if t == REG_LINK.0 => "REG_LINK".into(),
            Kind::Other(t) => format!("type {t}"),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Value {
    /// Empty: the key's default value.
    pub name: String,
    pub kind: Kind,
    pub data: Vec<u8>,
}

fn units(b: &[u8]) -> Vec<u16> {
    b.as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect()
}

fn bytes(u: impl Iterator<Item = u16>) -> Vec<u8> {
    u.flat_map(u16::to_le_bytes).collect()
}

fn hex(b: &[u8], between: &str) -> String {
    let v: Vec<String> = b.iter().map(|b| format!("{b:02x}")).collect();
    v.join(between)
}

impl Value {
    /// The texts of a list, or the one of a text.
    pub fn texts(&self) -> Vec<String> {
        let u = units(&self.data);
        match self.kind {
            Kind::List => u
                .split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect(),
            _ => {
                let n = u.iter().position(|&c| c == 0).unwrap_or(u.len());
                vec![String::from_utf16_lossy(&u[..n])]
            }
        }
    }

    pub fn number(&self) -> Option<u64> {
        match self.kind {
            Kind::Number => Some(u32::from_le_bytes(*self.data.first_chunk()?).into()),
            Kind::BigNumber => Some(u64::from_le_bytes(*self.data.first_chunk()?)),
            _ => None,
        }
    }

    /// The data in one line.
    pub fn text(&self) -> String {
        match self.kind {
            Kind::Text | Kind::Expand => self.texts().remove(0),
            Kind::List => self.texts().join(", "),
            Kind::Number | Kind::BigNumber => match self.number() {
                Some(n) => format!("{n} (0x{n:x})"),
                None => format!("(damaged) {}", hex(&self.data, " ")),
            },
            Kind::Binary | Kind::Other(_) => {
                let shown = &self.data[..self.data.len().min(256)];
                let more = if shown.len() < self.data.len() {
                    " …"
                } else {
                    ""
                };
                format!("{}{more}", hex(shown, " "))
            }
        }
    }

    /// The data as it is edited: a number in decimal, bytes in hexadecimal.
    pub fn editable(&self) -> String {
        match self.kind {
            Kind::Number | Kind::BigNumber => self.number().unwrap_or(0).to_string(),
            Kind::Binary | Kind::Other(_) => hex(&self.data, " "),
            Kind::List => self.texts().join("\n"),
            _ => self.texts().remove(0),
        }
    }

    /// Reads what [`Value::editable`] wrote and people type: numbers also as 0xFF, lists
    /// line by line. `Err` says what is wrong.
    pub fn parse(name: &str, kind: Kind, s: &str) -> Result<Self, &'static str> {
        let text = |s: &str| bytes(s.encode_utf16().chain([0]));
        let number = || {
            let t = s.trim();
            match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                Some(h) => u64::from_str_radix(h, 16).ok(),
                None => t
                    .parse::<u64>()
                    .ok()
                    .or_else(|| t.parse::<i64>().ok().map(|n| n as u64)),
            }
        };
        let data = match kind {
            Kind::Text | Kind::Expand => text(s),
            Kind::List => {
                let mut b: Vec<u8> = s.lines().filter(|l| !l.is_empty()).flat_map(text).collect();
                b.extend([0, 0]);
                b
            }
            Kind::Number => {
                let n = number().ok_or("That is not a number.")?;
                let small = u32::try_from(n)
                    .ok()
                    .or_else(|| i32::try_from(n as i64).ok().map(|n| n as u32));
                let n = small.ok_or("The number is too big.")?;
                n.to_le_bytes().to_vec()
            }
            Kind::BigNumber => {
                let n = number().ok_or("That is not a number.")?;
                n.to_le_bytes().to_vec()
            }
            Kind::Binary | Kind::Other(_) => {
                const WRONG: &str = "Bytes are pairs of 0 to 9 and a to f.";
                let digits: Vec<u8> = s
                    .bytes()
                    .filter(|b| !b.is_ascii_whitespace() && *b != b',')
                    .collect();
                if !digits.len().is_multiple_of(2) || !digits.iter().all(u8::is_ascii_hexdigit) {
                    return Err(WRONG);
                }
                digits
                    .chunks(2)
                    .filter_map(|p| u8::from_str_radix(core::str::from_utf8(p).ok()?, 16).ok())
                    .collect()
            }
        };
        Ok(Self {
            name: name.into(),
            kind,
            data,
        })
    }
}

/// An open key, closed on drop.
struct Open(HKEY);

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: owned and open; closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn check(r: WIN32_ERROR) -> crate::Result<()> {
    if r == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(crate::Error::from_hresult(r.to_hresult()))
    }
}

fn open(root: HKEY, path: &str, rights: REG_SAM_FLAGS) -> crate::Result<Open> {
    let w = crate::wide(path);
    let mut h = HKEY::default();
    // SAFETY: an open or predefined key, a NUL-terminated path and an out-pointer that
    // outlive the call.
    check(unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, rights, &mut h) })?;
    Ok(Open(h))
}

/// A key in an open one, or `None` when it is only a link to another key.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regopenkeyexw>
fn open_own(h: &Open, name: &str, rights: REG_SAM_FLAGS) -> crate::Result<Option<Open>> {
    let w = crate::wide(name);
    let mut k = HKEY::default();
    // SAFETY: an open key, a NUL-terminated name and an out-pointer that outlive the call.
    check(unsafe {
        RegOpenKeyExW(
            h.0,
            PCWSTR(w.as_ptr()),
            Some(REG_OPTION_OPEN_LINK.0),
            rights,
            &mut k,
        )
    })?;
    let k = Open(k);
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: an open key, a NUL-terminated name and an out-pointer that outlive the call.
    let r = unsafe {
        RegQueryValueExW(
            k.0,
            windows::core::w!("SymbolicLinkValue"),
            None,
            Some(&mut kind),
            None,
            None,
        )
    };
    Ok((r != ERROR_SUCCESS || kind != REG_LINK).then_some(k))
}

/// Whether there is a link to another key below one.
fn holds_link(h: &Open, depth: usize) -> bool {
    h.keys().iter().any(|n| match open_own(h, n, KEY_READ) {
        Ok(Some(k)) => depth < 100 && holds_link(&k, depth + 1),
        Ok(None) => true,
        Err(_) => false, // it can't be deleted either
    })
}

impl Open {
    /// How many keys, how many values, the longest value name (characters) and data (bytes).
    fn counts(&self) -> crate::Result<(u32, u32, u32, u32)> {
        let (mut keys, mut values, mut name, mut data) = (0, 0, 0, 0);
        // SAFETY: an open key; the out-pointers outlive the call.
        check(unsafe {
            RegQueryInfoKeyW(
                self.0,
                None,
                None,
                None,
                Some(&mut keys),
                None,
                None,
                Some(&mut values),
                Some(&mut name),
                Some(&mut data),
                None,
                None,
            )
        })?;
        Ok((keys, values, name, data))
    }

    /// The names of the keys in it, as the registry has them.
    fn keys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut name = [0u16; 256]; // at most 255 characters
        for i in 0.. {
            let mut n = name.len() as u32;
            // SAFETY: an open key; the buffer has the length passed.
            let r = unsafe {
                RegEnumKeyExW(
                    self.0,
                    i,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut n,
                    None,
                    None,
                    None,
                    None,
                )
            };
            match r {
                ERROR_SUCCESS => out.push(String::from_utf16_lossy(&name[..n as usize])),
                ERROR_NO_MORE_ITEMS => break,
                _ if i > 1_000_000 => break,
                _ if out.len() as u32 == i => break, // the key is going away
                _ => {}
            }
        }
        out
    }

    fn values(&self) -> crate::Result<Vec<Value>> {
        let (_, count, name, data) = self.counts()?;
        let mut name = vec![0u16; name as usize + 1];
        let mut data = vec![0u8; data as usize + 2];
        let mut out = Vec::with_capacity(count as usize);
        let mut i = 0;
        loop {
            let (mut n, mut d) = (name.len() as u32, data.len() as u32);
            let mut kind = 0u32;
            // SAFETY: an open key; both buffers have the lengths passed.
            let r = unsafe {
                RegEnumValueW(
                    self.0,
                    i,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut n,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut d),
                )
            };
            match r {
                ERROR_SUCCESS => out.push(Value {
                    name: String::from_utf16_lossy(&name[..n as usize]),
                    kind: Kind::of(kind),
                    data: data[..d as usize].to_vec(),
                }),
                // It grew since the key was asked.
                ERROR_MORE_DATA if name.len() < 20_000 => {
                    name.resize(20_000, 0);
                    data.resize((d as usize).max(data.len() * 2), 0);
                    continue;
                }
                _ => break,
            }
            i += 1;
        }
        Ok(out)
    }
}

/// A key below another.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Child {
    pub name: String,
    /// There are keys in it.
    pub keys: bool,
}

/// The keys in `key`, by name.
pub fn keys(key: &Key) -> crate::Result<Vec<Child>> {
    let h = open(key.root.raw(), &key.path, KEY_READ)?;
    let mut out: Vec<Child> = h
        .keys()
        .into_iter()
        .map(|name| Child {
            // What may not be opened may hold keys for all we know, but none to show.
            keys: open(h.0, &name, KEY_READ)
                .and_then(|k| k.counts())
                .is_ok_and(|c| c.0 > 0),
            name,
        })
        .collect();
    out.sort_by_cached_key(|c| c.name.to_lowercase());
    Ok(out)
}

/// The key with its path in the case the registry has it in, which does not tell cases apart.
/// Parts that are not there stay as they are.
pub fn spelled(key: &Key) -> Key {
    let mut out = Key::new(key.root, "");
    for part in key.path.split('\\').filter(|p| !p.is_empty()) {
        let known = open(out.root.raw(), &out.path, KEY_READ)
            .map(|h| h.keys())
            .unwrap_or_default();
        let name = known
            .iter()
            .find(|k| k.to_lowercase() == part.to_lowercase());
        out = out.child(name.map_or(part, String::as_str));
    }
    out
}

/// The values in `key`, by name, the default one first.
pub fn values(key: &Key) -> crate::Result<Vec<Value>> {
    let h = open(key.root.raw(), &key.path, KEY_READ)?;
    let mut out = h.values()?;
    out.sort_by_cached_key(|v| v.name.to_lowercase());
    Ok(out)
}

/// One value.
pub fn value(key: &Key, name: &str) -> crate::Result<Option<Value>> {
    let h = open(key.root.raw(), &key.path, KEY_READ)?;
    let w = crate::wide(name);
    let mut data = vec![0u8; 1024];
    loop {
        let mut kind = REG_VALUE_TYPE::default();
        let mut n = data.len() as u32;
        // SAFETY: an open key, a NUL-terminated name, a buffer of the length passed.
        let r = unsafe {
            RegQueryValueExW(
                h.0,
                PCWSTR(w.as_ptr()),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut n),
            )
        };
        match r {
            ERROR_SUCCESS => {
                data.truncate(n as usize);
                return Ok(Some(Value {
                    name: name.into(),
                    kind: Kind::of(kind.0),
                    data,
                }));
            }
            ERROR_MORE_DATA => data.resize(n as usize, 0),
            ERROR_FILE_NOT_FOUND => return Ok(None),
            e => return check(e).map(|()| None),
        }
    }
}

/// Writes a value, new or not.
pub fn set(key: &Key, v: &Value) -> crate::Result<()> {
    let h = open(key.root.raw(), &key.path, KEY_SET_VALUE)?;
    let w = crate::wide(&v.name);
    // SAFETY: an open key and a NUL-terminated name; the binding passes the data's length.
    check(unsafe {
        RegSetValueExW(
            h.0,
            PCWSTR(w.as_ptr()),
            None,
            REG_VALUE_TYPE(v.kind.raw()),
            Some(&v.data),
        )
    })
}

pub fn delete_value(key: &Key, name: &str) -> crate::Result<()> {
    let h = open(key.root.raw(), &key.path, KEY_SET_VALUE)?;
    let w = crate::wide(name);
    // SAFETY: an open key and a NUL-terminated name.
    check(unsafe { RegDeleteValueW(h.0, PCWSTR(w.as_ptr())) })
}

/// Gives a value another name, unless something has that name.
pub fn rename_value(key: &Key, from: &str, to: &str) -> crate::Result<()> {
    if value(key, to)?.is_some() && !from.eq_ignore_ascii_case(to) {
        return check(ERROR_ALREADY_EXISTS);
    }
    let mut v = value(key, from)?.ok_or_else(|| not_found().unwrap_err())?;
    v.name = to.into();
    if from.eq_ignore_ascii_case(to) {
        // The same name to the registry: the old one goes first.
        delete_value(key, from)?;
        return set(key, &v);
    }
    set(key, &v)?;
    delete_value(key, from)
}

fn not_found() -> crate::Result<()> {
    check(ERROR_FILE_NOT_FOUND)
}

/// Makes a key, unless there is one.
pub fn create_key(key: &Key) -> crate::Result<()> {
    if open(key.root.raw(), &key.path, KEY_READ).is_ok() {
        return check(ERROR_ALREADY_EXISTS);
    }
    let parent = key.parent().ok_or_else(|| not_found().unwrap_err())?;
    let h = open(parent.root.raw(), &parent.path, KEY_WRITE)?;
    let w = crate::wide(key.name());
    let mut new = HKEY::default();
    // SAFETY: an open key, a NUL-terminated name, an out-pointer; the new key is closed.
    check(unsafe {
        RegCreateKeyExW(
            h.0,
            PCWSTR(w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ,
            None,
            &mut new,
            None,
        )
    })?;
    drop(Open(new));
    Ok(())
}

/// Deletes a key with everything in it. Not the ones directly below a root.
pub fn delete_key(key: &Key) -> crate::Result<()> {
    use windows::Win32::Foundation::E_INVALIDARG;
    if key.essential() {
        return Err(E_INVALIDARG.into());
    }
    let parent = key.parent().ok_or_else(|| not_found().unwrap_err())?;
    let rights = KEY_READ | KEY_WRITE;
    let h = open(parent.root.raw(), &parent.path, rights)?;
    // Windows doesn't say whether it stops at a link, or empties the key it leads to.
    if open_own(&h, key.name(), KEY_READ)?.is_none_or(|k| holds_link(&k, 0)) {
        return Err(crate::Error::new(
            E_INVALIDARG,
            "There is a link to another key in it, which could be emptied too.",
        ));
    }
    let w = crate::wide(key.name());
    // SAFETY: an open key and a NUL-terminated name.
    check(unsafe { RegDeleteTreeW(h.0, PCWSTR(w.as_ptr())) })
}

pub fn rename_key(key: &Key, to: &str) -> crate::Result<()> {
    use windows::Win32::Foundation::E_INVALIDARG;
    if key.essential() || to.is_empty() || to.contains('\\') {
        return Err(E_INVALIDARG.into());
    }
    let h = open(key.root.raw(), &key.path, KEY_READ | KEY_WRITE)?;
    let w = crate::wide(to);
    // SAFETY: an open key; no name means that key itself; the new name is NUL-terminated.
    check(unsafe { RegRenameKey(h.0, PCWSTR::null(), PCWSTR(w.as_ptr())) })
}

/// How many keys and values there are in `key`, all the way down, up to a limit.
pub fn size(key: &Key) -> (usize, usize) {
    fn walk(h: &Open, depth: usize, n: &mut (usize, usize)) {
        n.1 += h.counts().map_or(0, |c| c.1 as usize);
        for name in h.keys() {
            if n.0 >= 100_000 || depth > 64 {
                return;
            }
            n.0 += 1;
            if let Ok(k) = open(h.0, &name, KEY_READ) {
                walk(&k, depth + 1, n);
            }
        }
    }
    let mut n = (0, 0);
    if let Ok(h) = open(key.root.raw(), &key.path, KEY_READ) {
        walk(&h, 0, &mut n);
    }
    n
}

// --- Searching ------------------------------------------------------------------------------

/// Something a search found: a key by its name, or a value by its name or data.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    pub key: Key,
    pub value: Option<Value>,
}

/// Looks for `what` in names and data of everything in `key`. `found` is told of each and
/// `at` of each key that is looked into; the search goes on while both return true. Returns
/// how many keys could not be read.
pub fn search(
    key: &Key,
    what: &str,
    mut found: impl FnMut(Found) -> bool,
    mut at: impl FnMut(&Key) -> bool,
) -> usize {
    struct Search<'a> {
        what: String,
        found: &'a mut dyn FnMut(Found) -> bool,
        at: &'a mut dyn FnMut(&Key) -> bool,
        denied: usize,
    }
    impl Search<'_> {
        fn walk(&mut self, parent: HKEY, name: &str, key: &Key, depth: usize) -> bool {
            if !(self.at)(key) {
                return false;
            }
            let Ok(h) = open(parent, name, KEY_READ) else {
                self.denied += 1;
                return true;
            };
            for v in h.values().unwrap_or_default() {
                let hit = v.name.to_lowercase().contains(&self.what)
                    || (matches!(v.kind, Kind::Text | Kind::Expand | Kind::List)
                        && v.text().to_lowercase().contains(&self.what));
                if hit
                    && !(self.found)(Found {
                        key: key.clone(),
                        value: Some(v),
                    })
                {
                    return false;
                }
            }
            for name in h.keys() {
                let k = key.child(&name);
                if name.to_lowercase().contains(&self.what)
                    && !(self.found)(Found {
                        key: k.clone(),
                        value: None,
                    })
                {
                    return false;
                }
                if depth < 100 && !self.walk(h.0, &name, &k, depth + 1) {
                    return false;
                }
            }
            true
        }
    }
    let mut s = Search {
        what: what.to_lowercase(),
        found: &mut found,
        at: &mut at,
        denied: 0,
    };
    s.walk(key.root.raw(), &key.path, key, 0);
    s.denied
}

// --- .reg files -----------------------------------------------------------------------------

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A value as a line (or lines) of a .reg file.
fn reg_line(v: &Value) -> String {
    let name = if v.name.is_empty() {
        "@".to_string()
    } else {
        quoted(&v.name)
    };
    // Text in quotes when it can be said so: ended as it should be, on one line.
    if v.kind == Kind::Text {
        let t = v.texts().remove(0);
        let plain = bytes(t.encode_utf16().chain([0])) == v.data;
        if plain && !t.contains(['\r', '\n']) {
            return format!("{name}={}", quoted(&t));
        }
    }
    if v.kind == Kind::Number
        && let Some(n) = v.number()
        && v.data.len() == 4
    {
        return format!("{name}=dword:{n:08x}");
    }
    let kind = match v.kind {
        Kind::Binary => "hex:".to_string(),
        k => format!("hex({:x}):", k.raw()),
    };
    let mut line = format!("{name}={kind}");
    let mut out = String::new();
    for (i, b) in v.data.iter().enumerate() {
        line.push_str(&format!("{b:02x}"));
        if i + 1 < v.data.len() {
            line.push(',');
            if line.chars().count() > 76 {
                out.push_str(&line);
                out.push_str("\\\r\n");
                line = "  ".into();
            }
        }
    }
    out + &line
}

/// A key and everything in it as the text of a .reg file.
pub fn export(key: &Key) -> crate::Result<String> {
    fn walk(h: &Open, key: &Key, out: &mut String, depth: usize) {
        out.push_str(&format!("[{key}]\r\n"));
        for v in h.values().unwrap_or_default() {
            out.push_str(&reg_line(&v));
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        for name in h.keys() {
            // What a link leads to is another key's; a file that had it would write it there.
            match open_own(h, &name, KEY_READ) {
                Ok(Some(k)) if depth < 100 => walk(&k, &key.child(&name), out, depth + 1),
                Ok(None) => out.push_str(&format!("; {name} is a link to another key\r\n\r\n")),
                _ => {}
            }
        }
    }
    let h = open(key.root.raw(), &key.path, KEY_READ)?;
    let mut out = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    walk(&h, key, &mut out, 0);
    Ok(out)
}

/// Writes a .reg file, in the encoding regedit writes: UTF-16 with a mark.
pub fn write_reg_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let mut b = vec![0xFF, 0xFE];
    b.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(path, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_parsed() {
        let k = |s| Key::parse(s).map(|k| k.to_string());
        let hklm = Some(r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft".to_string());
        assert_eq!(k(r"HKLM\SOFTWARE\Microsoft"), hklm);
        assert_eq!(k(r"hklm:\SOFTWARE\\Microsoft\"), hklm);
        assert_eq!(k(r"Computer\HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft"), hklm);
        assert_eq!(k(r"[HKEY_LOCAL_MACHINE/SOFTWARE/Microsoft]"), hklm);
        assert_eq!(k("Computer/HKLM/SOFTWARE/Microsoft"), hklm);
        // As the address bar itself writes it.
        for slash in [
            r"HKEY_CLASSES_ROOT\MIME\Database\Content Type\text/html",
            r"HKEY_CLASSES_ROOT\a/b",
        ] {
            assert_eq!(k(slash).as_deref(), Some(slash));
        }
        assert_eq!(k("HKCU").as_deref(), Some("HKEY_CURRENT_USER"));
        assert_eq!(k("nonsense"), None);
        assert_eq!(k(""), None);
        let key = Key::parse(r"HKCU\A\B").unwrap();
        assert_eq!(key.name(), "B");
        assert_eq!(key.parent().unwrap().path, "A");
        assert!(!key.essential());
        assert!(key.parent().unwrap().essential());
    }

    #[test]
    fn links_are_told_from_keys() {
        // Only reads: CurrentControlSet is a link to one of the sets beside it.
        let h = open(HKEY_LOCAL_MACHINE, "SYSTEM", KEY_READ).unwrap();
        assert!(
            open_own(&h, "CurrentControlSet", KEY_READ)
                .unwrap()
                .is_none()
        );
        let set = open_own(&h, "ControlSet001", KEY_READ).unwrap();
        assert!(set.is_some_and(|k| !k.keys().is_empty()));
        assert!(open_own(&h, "No such key", KEY_READ).is_err());
    }

    #[test]
    fn values_are_parsed() {
        let p = |k, s| Value::parse("v", k, s);
        assert_eq!(p(Kind::Number, "0x10").unwrap().number(), Some(16));
        assert_eq!(p(Kind::Number, "-1").unwrap().number(), Some(0xFFFF_FFFF));
        assert!(p(Kind::Number, "4294967296").is_err());
        assert!(p(Kind::Number, "x").is_err());
        assert_eq!(
            p(Kind::Binary, "0a FF,1").map(|_| ()),
            Err("Bytes are pairs of 0 to 9 and a to f.")
        );
        assert_eq!(p(Kind::Binary, "0a FF").unwrap().data, [10, 255]);
        let l = p(Kind::List, "one\ntwo").unwrap();
        assert_eq!(l.texts(), ["one", "two"]);
        assert_eq!(l.editable(), "one\ntwo");
        assert_eq!(p(Kind::Text, "hi").unwrap().text(), "hi");
    }

    #[test]
    fn reg_lines() {
        let v = |k, s| reg_line(&Value::parse("n", k, s).unwrap());
        assert_eq!(v(Kind::Text, r#"a\b"c"#), r#""n"="a\\b\"c""#);
        assert_eq!(v(Kind::Number, "255"), r#""n"=dword:000000ff"#);
        assert_eq!(v(Kind::Binary, "01 02"), r#""n"=hex:01,02"#);
        assert_eq!(v(Kind::Expand, "a"), r#""n"=hex(2):61,00,00,00"#);
        let long = v(Kind::Binary, &"00 ".repeat(60));
        assert!(long.lines().all(|l| l.len() <= 81));
        assert!(long.contains(",\\\r\n  00"));
        let d = Value {
            name: String::new(),
            kind: Kind::Other(0),
            data: vec![],
        };
        assert_eq!(reg_line(&d), "@=hex(0):");
    }

    /// Everything that writes, in a key of its own that is deleted.
    #[test]
    fn changes_under_a_test_key() {
        let root = Key::new(
            Root::CurrentUser,
            &format!(r"Software\CrowShellTest\registry-{}", std::process::id()),
        );
        struct Clean(Key);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = delete_key(&self.0);
                // Also the key above, unless another test still uses it.
                let up = self.0.parent().unwrap();
                if keys(&up).is_ok_and(|k| k.is_empty()) {
                    let _ = delete_key(&up);
                }
            }
        }
        let _ = create_key(&root.parent().unwrap());
        create_key(&root).unwrap();
        let _clean = Clean(root.clone());
        assert!(create_key(&root).is_err());

        let v = Value::parse("word", Kind::Text, "needle in it").unwrap();
        set(&root, &v).unwrap();
        assert_eq!(value(&root, "word").unwrap(), Some(v.clone()));
        assert_eq!(value(&root, "nothing").unwrap(), None);
        rename_value(&root, "word", "Word").unwrap();
        rename_value(&root, "Word", "other").unwrap();
        assert_eq!(values(&root).unwrap().len(), 1);
        assert_eq!(values(&root).unwrap()[0].name, "other");

        let shouted = Key::parse(&root.to_string().to_uppercase()).unwrap();
        assert_eq!(spelled(&shouted), root);

        let a = root.child("a");
        create_key(&a).unwrap();
        create_key(&a.child("needle key")).unwrap();
        rename_key(&a, "b").unwrap();
        let k = keys(&root).unwrap();
        assert_eq!(k.len(), 1);
        assert_eq!((k[0].name.as_str(), k[0].keys), ("b", true));
        assert_eq!(size(&root), (2, 1));

        let mut hits = Vec::new();
        let denied = search(
            &root,
            "NEEDLE",
            |f| {
                hits.push((f.key.name().to_string(), f.value.is_some()));
                true
            },
            |_| true,
        );
        assert_eq!(denied, 0);
        assert_eq!(
            hits,
            [
                (root.name().to_string(), true),
                ("needle key".to_string(), false)
            ]
        );

        let text = export(&root).unwrap();
        assert!(text.contains("\"other\"=\"needle in it\""));
        assert!(text.contains("\\b\\needle key]"));

        delete_value(&root, "other").unwrap();
        assert!(values(&root).unwrap().is_empty());
        delete_key(&root.child("b")).unwrap();
        assert!(keys(&root).unwrap().is_empty());
    }

    #[test]
    fn essential_keys_stay() {
        for k in ["HKLM", r"HKLM\SOFTWARE", r"HKCU\Software", "HKCR"] {
            assert!(Key::parse(k).unwrap().essential());
        }
    }
}
