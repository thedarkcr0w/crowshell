//! Drives encrypted with BitLocker. Whether one is, anybody may know ([`protection`]);
//! everything else is for administrators, through the WMI class Windows documents for it.
//! Blocks: worker threads with COM only.
//!
//! A drive is never encrypted before its recovery key is in a file on another drive
//! ([`save_key`], which [`turn_on`] checks). The key itself is never given back from here.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/secprov/win32-encryptablevolume>
//! - <https://learn.microsoft.com/en-us/windows/win32/secprov/encryptafterhardwaretest-win32-encryptablevolume>
//! - <https://learn.microsoft.com/en-us/windows/win32/secprov/protectkeywithnumericalpassword-win32-encryptablevolume>
//! - <https://learn.microsoft.com/en-us/windows/win32/secprov/disablekeyprotectors-win32-encryptablevolume>

use std::io::Write;
use std::path::{Component, Path, Prefix};

use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{PCWSTR, w};

use crate::hw::wmi::{self, Answer, Arg, Value, Wmi};

const NAMESPACE: &str = r"root\cimv2\Security\MicrosoftVolumeEncryption";
const CLASS: &str = "Win32_EncryptableVolume";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    On,
    Off,
    Encrypting,
    Decrypting,
    /// Encrypted, but the key lies open on the drive.
    Suspended,
    /// Nobody typed its password yet.
    Locked,
    /// Encrypted, but waiting for somebody to save its recovery key: until then the key lies
    /// open on the drive.
    Waiting,
}

/// How a drive ("C") is protected, as the shell says to everybody; `None` when it does not.
/// The property `System.Volume.BitLockerProtection` is part of Windows' property system; its
/// numbers are not described by Microsoft, and any other than these is "doesn't say".
pub fn protection(letter: char) -> Option<Protection> {
    use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
    let path = crate::wide(&format!(r"{letter}:\"));
    let mut key = Default::default();
    // SAFETY: COM is initialized on this thread; NUL-terminated strings; the interface is
    // released on drop.
    let n = unsafe {
        PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &mut key).ok()?;
        let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        item.GetInt32(&key).ok()?
    };
    Some(match n {
        1 => Protection::On,
        2 => Protection::Off,
        3 => Protection::Encrypting,
        4 => Protection::Decrypting,
        5 => Protection::Suspended,
        6 => Protection::Locked,
        8 => Protection::Waiting,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Windows,
    Fixed,
    Removable,
}

/// A drive as an administrator sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub letter: char,
    pub of: Of,
    pub protection: Protection,
    /// Percent encrypted.
    pub percent: u32,
    /// Encrypting or decrypting stopped for now.
    pub paused: bool,
    /// Windows' number for how it is encrypted.
    method: u32,
    /// It has a recovery key.
    pub has_key: bool,
    /// Encrypting begins when the PC was restarted.
    pub after_restart: bool,
}

impl Drive {
    /// How it is encrypted.
    pub fn method(&self) -> Option<&'static str> {
        Some(match self.method {
            1 => "AES 128 with diffuser",
            2 => "AES 256 with diffuser",
            3 => "AES 128",
            4 => "AES 256",
            5 => "by the drive itself",
            6 => "XTS-AES 128",
            7 => "XTS-AES 256",
            _ => return None,
        })
    }

    /// As one word of an errand's answer.
    pub fn pack(&self) -> String {
        let of = match self.of {
            Of::Windows => 0,
            Of::Fixed => 1,
            Of::Removable => 2,
        };
        let n = [
            of,
            self.protection as u32,
            self.percent,
            u32::from(self.paused),
            self.method,
            u32::from(self.has_key),
            u32::from(self.after_restart),
        ];
        n.iter()
            .fold(self.letter.to_string(), |s, n| format!("{s} {n}"))
    }

    pub fn unpack(s: &str) -> Option<Self> {
        use Protection::*;
        let mut words = s.split(' ');
        let letter = words.next()?.chars().next()?;
        let n: Vec<u32> = words.filter_map(|w| w.parse().ok()).collect();
        let &[
            of,
            protection,
            percent,
            paused,
            method,
            has_key,
            after_restart,
        ] = n.as_slice()
        else {
            return None;
        };
        let all = [On, Off, Encrypting, Decrypting, Suspended, Locked, Waiting];
        Some(Self {
            letter,
            of: match of {
                0 => Of::Windows,
                1 => Of::Fixed,
                _ => Of::Removable,
            },
            protection: all.into_iter().find(|p| *p as u32 == protection)?,
            percent,
            paused: paused != 0,
            method,
            has_key: has_key != 0,
            after_restart: after_restart != 0,
        })
    }
}

/// What the numbers of the WMI class mean. (Pure; unit tested.)
fn protection_of(conversion: u32, protected: u32, locked: bool) -> Protection {
    match (conversion, protected) {
        _ if locked => Protection::Locked,
        (0, _) => Protection::Off,
        (2 | 4, _) => Protection::Encrypting,
        (3 | 5, _) => Protection::Decrypting,
        (_, 1) => Protection::On,
        _ => Protection::Suspended,
    }
}

// The kinds of protectors.
const TPM: i32 = 1;
const NUMBERS: i32 = 3;
const PASSWORD: i32 = 8;

struct Volume {
    wmi: Wmi,
    path: String,
    letter: char,
    of: Of,
}

/// What went wrong, for people.
fn said(e: crate::Error) -> String {
    match e.code().0 as u32 {
        0x8004_1010 | 0x8004_100E => "This Windows has no BitLocker".into(),
        n => format!("{} ({n:#010x})", e.message().trim_end()),
    }
}

impl Volume {
    fn all() -> Result<Vec<Self>, String> {
        let rows = Wmi::connect(NAMESPACE)
            .and_then(|w| {
                w.query(
                    &format!("SELECT * FROM {CLASS}"),
                    &["DeviceID", "DriveLetter", "VolumeType"],
                )
            })
            .map_err(said)?;
        let mut v = Vec::new();
        for r in rows {
            let letter = r[1].text().and_then(|t| t.chars().next());
            let (Some(id), Some(letter)) = (r[0].text(), letter) else {
                continue; // a drive nobody sees
            };
            v.push(Self {
                path: format!("{CLASS}.DeviceID=\"{}\"", wmi::quoted(id)),
                letter: letter.to_ascii_uppercase(),
                of: match r[2].number().map(|n| n as u32) {
                    Some(0) => Of::Windows,
                    Some(2) => Of::Removable,
                    _ => Of::Fixed,
                },
                wmi: Wmi::connect(NAMESPACE).map_err(said)?,
            });
        }
        v.sort_by_key(|d| d.letter);
        Ok(v)
    }

    fn find(letter: char) -> Result<Self, String> {
        let mut all = Self::all()?.into_iter();
        all.find(|v| v.letter.eq_ignore_ascii_case(&letter))
            .ok_or_else(|| "The drive is not there any more".into())
    }

    fn call(&self, method: &str, args: &[(&str, Arg<'_>)]) -> Result<Answer, String> {
        self.wmi
            .call(CLASS, &self.path, method, args)
            .and_then(Answer::ok)
            .map_err(said)
    }

    fn number(&self, method: &str, name: &str) -> Option<u32> {
        let a = self.call(method, &[]).ok()?;
        a.get(name).number().map(|n| n as u32)
    }

    /// The ids of its protectors of a kind.
    fn protectors(&self, kind: i32) -> Result<Vec<String>, String> {
        let a = self.call(
            "GetKeyProtectors",
            &[("KeyProtectorType", Arg::Number(kind))],
        )?;
        Ok(a.get("VolumeKeyProtectorID").list().to_vec())
    }

    fn read(&self) -> Drive {
        let locked = self.number("GetLockStatus", "LockStatus") == Some(1);
        let conversion = self.call(
            "GetConversionStatus",
            &[("PrecisionFactor", Arg::Number(0))],
        );
        let (mut state, mut percent) = (0, 0);
        if let Ok(a) = &conversion {
            let n = |name| a.get(name).number().unwrap_or(0.0) as u32;
            (state, percent) = (n("ConversionStatus"), n("EncryptionPercentage"));
        }
        let protected = self.number("GetProtectionStatus", "ProtectionStatus");
        Drive {
            letter: self.letter,
            of: self.of,
            protection: protection_of(state, protected.unwrap_or(0), locked),
            percent,
            paused: matches!(state, 4 | 5),
            method: self
                .number("GetEncryptionMethod", "EncryptionMethod")
                .unwrap_or(0),
            has_key: self.protectors(NUMBERS).is_ok_and(|v| !v.is_empty()),
            after_restart: self.number("GetHardwareTestStatus", "TestStatus") == Some(2),
        }
    }

    /// Its recovery keys: their ids and numbers.
    fn keys(&self) -> Result<Vec<(String, String)>, String> {
        let mut v = Vec::new();
        for id in self.protectors(NUMBERS)? {
            let a = self.call(
                "GetKeyProtectorNumericalPassword",
                &[("VolumeKeyProtectorID", Arg::Text(&id))],
            )?;
            if let Value::Text(n) = a.get("NumericalPassword") {
                v.push((id, n));
            }
        }
        Ok(v)
    }

    fn delete_protector(&self, id: &str) {
        let _ = self.call(
            "DeleteKeyProtector",
            &[("VolumeKeyProtectorID", Arg::Text(id))],
        );
    }
}

/// Every drive that has or could have BitLocker. Needs an administrator.
pub fn list() -> Result<Vec<Drive>, String> {
    Ok(Volume::all()?.iter().map(Volume::read).collect())
}

/// Whether a recovery key may be saved there: not on the drive it is for, which it couldn't
/// be read from when it is needed. (Pure; unit tested.)
pub fn good_place(letter: char, file: &Path) -> Result<(), &'static str> {
    let Some(Component::Prefix(p)) = file.components().next() else {
        return Err("Choose a file on a drive");
    };
    match p.kind() {
        Prefix::Disk(d) | Prefix::VerbatimDisk(d) if (d as char).eq_ignore_ascii_case(&letter) => {
            Err("The key can't be on the drive it opens: choose another drive or a USB stick")
        }
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) => Ok(()),
        _ => Err("Choose a file on a drive"),
    }
}

/// The name offered for a drive's recovery key.
pub fn key_file_name(letter: char) -> String {
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    format!("BitLocker recovery key {letter} {pc}.txt")
}

fn key_text(letter: char, keys: &[(String, String)]) -> String {
    let mut s = format!(
        "BitLocker recovery key of drive {letter}:\r\n\r\n\
         Whoever has this key can read the drive. Keep it away from the PC. Windows asks for\r\n\
         it when the drive can't be opened otherwise, and shows the identifier of the one it\r\n\
         wants.\r\n"
    );
    for (id, number) in keys {
        let id = id.trim_matches(['{', '}']);
        s.push_str(&format!(
            "\r\nIdentifier:\r\n\r\n\t{id}\r\n\r\nRecovery key:\r\n\r\n\t{number}\r\n"
        ));
    }
    s
}

/// Writes a drive's recovery key to a new file, making one if it has none, and reads it back.
/// Needs an administrator.
pub fn save_key(letter: char, file: &Path) -> Result<(), String> {
    good_place(letter, file)?;
    let v = Volume::find(letter)?;
    let mut new = None;
    if v.protectors(NUMBERS)?.is_empty() {
        let a = v.call("ProtectKeyWithNumericalPassword", &[])?;
        new = a.get("VolumeKeyProtectorID").text().map(String::from);
    }
    let saved = v.keys().and_then(|keys| match keys.is_empty() {
        true => Err("Windows doesn't give the key out".into()),
        false => write_new(file, &key_text(letter, &keys)),
    });
    if saved.is_err()
        && let Some(id) = new
    {
        v.delete_protector(&id);
    }
    saved
}

/// Writes a file that was not there, and makes sure that it is.
fn write_new(file: &Path, text: &str) -> Result<(), String> {
    let write = || -> std::io::Result<bool> {
        let mut f = std::fs::File::create_new(file)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        Ok(std::fs::read_to_string(file)? == text)
    };
    match write() {
        Ok(true) => Ok(()),
        Ok(false) => Err("The file doesn't have in it what was written".into()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err("There is such a file already: choose another name".into())
        }
        Err(e) => Err(format!("The key was not saved: {e}")),
    }
}

/// Encrypts a drive whose recovery key is in `key_file`: with the PC's TPM after a restart
/// that proves that Windows starts with it (Windows' drive), or with a password. Only what is
/// used. Needs an administrator.
pub fn turn_on(letter: char, password: &str, key_file: &Path) -> Result<(), String> {
    good_place(letter, key_file)?;
    let v = Volume::find(letter)?;
    if v.read().protection != Protection::Off {
        return Err("The drive is encrypted already".into());
    }
    let saved = std::fs::read_to_string(key_file).unwrap_or_default();
    if !v.keys()?.iter().any(|(_, n)| saved.contains(n.as_str())) {
        return Err("The recovery key is not in its file any more: save it again".into());
    }
    let used_only = ("EncryptionFlags", Arg::Number(1));
    let mut new = None;
    let added = |a: Answer| a.get("VolumeKeyProtectorID").text().map(String::from);
    let started = match v.of {
        Of::Windows => {
            if v.protectors(TPM)?.is_empty() {
                new = added(v.call("ProtectKeyWithTPM", &[])?);
            }
            v.call("EncryptAfterHardwareTest", &[used_only])
        }
        _ => {
            good_password(password)?;
            if v.protectors(PASSWORD)?.is_empty() {
                let args = [("PassPhrase", Arg::Text(password))];
                new = added(v.call("ProtectKeyWithPassPhrase", &args)?);
            }
            v.call("Encrypt", &[used_only])
        }
    };
    if started.is_err()
        && let Some(id) = new
    {
        v.delete_protector(&id);
    }
    started.map(drop)
}

/// Whether a password is good enough for a drive. (Pure; unit tested.)
pub fn good_password(p: &str) -> Result<(), &'static str> {
    match p.chars().count() {
        0..8 => Err("The drive's password needs 8 letters at least"),
        _ => Ok(()),
    }
}

/// Takes the recovery key of a drive that was not encrypted after all away again.
pub fn forget_key(letter: char) -> Result<(), String> {
    let v = Volume::find(letter)?;
    // It has to say so: a drive that doesn't answer may be encrypted, and need its key.
    let open = v.number("GetConversionStatus", "ConversionStatus") == Some(0);
    let d = v.read();
    if open && d.protection == Protection::Off && !d.after_restart {
        for id in v.protectors(NUMBERS)? {
            v.delete_protector(&id);
        }
    }
    Ok(())
}

/// Leaves the drive encrypted but opens it to everybody: Windows' own until the next
/// restart, others until [`resume`]. Needs an administrator.
pub fn suspend(letter: char) -> Result<(), String> {
    let v = Volume::find(letter)?;
    let args: &[_] = match v.of {
        Of::Windows => &[("DisableCount", Arg::Number(1))],
        _ => &[],
    };
    v.call("DisableKeyProtectors", args).map(drop)
}

/// Ends [`suspend`], or protects a drive Windows encrypted by itself for the first time.
pub fn resume(letter: char) -> Result<(), String> {
    let v = Volume::find(letter)?;
    if v.protectors(NUMBERS)?.is_empty() {
        return Err("Save its recovery key first: without one it could lock you out".into());
    }
    v.call("EnableKeyProtectors", &[]).map(drop)
}

/// Goes on with encrypting or decrypting, or stops for now.
pub fn pause(letter: char, yes: bool) -> Result<(), String> {
    let method = match yes {
        true => "PauseConversion",
        false => "ResumeConversion",
    };
    Volume::find(letter)?.call(method, &[]).map(drop)
}

/// Decrypts a drive. Needs an administrator.
pub fn turn_off(letter: char) -> Result<(), String> {
    Volume::find(letter)?.call("Decrypt", &[]).map(drop)
}

/// A recovery key as people type it, with its dashes; `None` when it is none. (Pure; unit
/// tested.)
fn recovery_key(s: &str) -> Option<String> {
    let digits: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if digits.len() != 48 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = (0..8).map(|i| &digits[i * 6..i * 6 + 6]).collect();
    Some(parts.join("-"))
}

/// Opens a locked drive with its password or recovery key.
pub fn unlock(letter: char, secret: &str) -> Result<(), String> {
    let v = Volume::find(letter)?;
    match recovery_key(secret) {
        Some(key) => v.call(
            "UnlockWithNumericalPassword",
            &[("NumericalPassword", Arg::Text(&key))],
        ),
        None => v.call("UnlockWithPassPhrase", &[("PassPhrase", Arg::Text(secret))]),
    }
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_numbers_mean() {
        assert_eq!(protection_of(0, 0, false), Protection::Off);
        assert_eq!(protection_of(1, 1, false), Protection::On);
        assert_eq!(protection_of(1, 0, false), Protection::Suspended);
        assert_eq!(protection_of(2, 0, false), Protection::Encrypting);
        assert_eq!(protection_of(5, 1, false), Protection::Decrypting);
        assert_eq!(protection_of(0, 2, true), Protection::Locked);
    }

    #[test]
    fn keys_are_kept_elsewhere() {
        let ok = |l, p: &str| good_place(l, Path::new(p)).is_ok();
        assert!(ok('C', r"E:\key.txt") && ok('C', r"\\server\share\key.txt"));
        assert!(!ok('C', r"c:\key.txt") && !ok('c', r"C:\key.txt"));
        assert!(!ok('C', r"\\?\C:\key.txt") && !ok('C', "key.txt") && !ok('C', r"\\.\pipe\x"));
        let text = key_text('D', &[("{1-2}".into(), "111111-222222".into())]);
        assert!(text.contains("\t1-2\r\n") && text.contains("\t111111-222222\r\n"));
        assert!(good_password("12345678").is_ok() && good_password("1234567").is_err());
    }

    #[test]
    fn writes_a_key_once() {
        let file = std::env::temp_dir().join(format!("crow-key-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(write_new(&file, "a key"), Ok(()));
        assert!(write_new(&file, "another").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a key");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn tells_keys_from_passwords() {
        let key = "123456".repeat(8);
        let dashed = recovery_key(&key).unwrap();
        assert_eq!(dashed.len(), 48 + 7);
        assert_eq!(recovery_key(&format!(" {dashed} ")), Some(dashed));
        assert_eq!(recovery_key("correct horse"), None);
        assert_eq!(recovery_key(&key[1..]), None);
    }

    #[test]
    fn drives_travel() {
        let d = Drive {
            letter: 'D',
            of: Of::Fixed,
            protection: Protection::Waiting,
            percent: 42,
            paused: true,
            method: 7,
            has_key: true,
            after_restart: false,
        };
        assert_eq!(Drive::unpack(&d.pack()), Some(d));
        assert_eq!(Drive::unpack("D 1 2"), None);
    }

    /// Reads only.
    #[test]
    #[ignore = "reads this machine's drives"]
    fn reads_drives() {
        let _com = crate::com::init_mta().unwrap();
        println!("C: {:?}", protection('C'));
        for d in list().unwrap_or_default() {
            println!("{d:?} {:?} / shell {:?}", d.method(), protection(d.letter));
        }
    }
}
