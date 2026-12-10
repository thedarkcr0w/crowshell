//! Folders shared from this PC, who uses them, and the shared folders of others. Blocks:
//! worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netshareenum>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netshareadd>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netsharedel>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netsessionenum>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netsessiondel>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netfileenum>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmshare/nf-lmshare-netfileclose>
//! - <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::Storage::FileSystem::{
    FILE_INFO_3, FILE_INFO_FLAGS_PERMISSIONS, NetFileClose, NetFileEnum, NetSessionDel,
    NetSessionEnum, NetShareAdd, NetShareDel, NetShareEnum, SESSION_INFO_1, SHARE_INFO_1,
    SHARE_INFO_502, SHARE_TYPE, STYPE_DISKTREE, STYPE_SPECIAL,
};
use windows::core::{PCWSTR, PWSTR};

/// A folder shared from this PC, or by another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub name: String,
    /// Empty when Windows does not say.
    pub path: String,
    pub remark: String,
    /// How many use it now.
    pub users: u32,
    /// One Windows makes for administrators ("C$").
    pub windows: bool,
    /// Whether everyone may change what is in it; `None`: it is not for everyone.
    pub write: Option<bool>,
}

/// Somebody who is connected to this PC's folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The other PC.
    pub pc: String,
    pub user: String,
    pub files: u32,
    pub seconds: u32,
}

/// A file somebody has open here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub id: u32,
    pub path: String,
    pub user: String,
    pub writing: bool,
}

/// What a Net function allocated.
struct Buffer(*mut u8);

impl Drop for Buffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by a Net function, freed once.
            unsafe { NetApiBufferFree(Some(self.0.cast())) };
        }
    }
}

fn check(code: u32) -> crate::Result<()> {
    let said = match code {
        0 => return Ok(()),
        2114 => "The service that shares folders doesn't run",
        2118 => "Something is shared by that name already",
        2310 => "Nothing is shared by that name",
        n => return Err(WIN32_ERROR(n).to_hresult().into()),
    };
    Err(crate::Error::new(WIN32_ERROR(code).to_hresult(), said))
}

/// # Safety
/// `p` is null or a NUL-terminated string.
unsafe fn text(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// Reads a list of `T`s by `f`, which is given the buffer and the number of entries.
fn enumerate<T, U>(
    f: impl FnOnce(*mut *mut u8, *mut u32, *mut u32) -> u32,
    read: impl Fn(&T) -> U,
) -> crate::Result<Vec<U>> {
    let mut buf = Buffer(core::ptr::null_mut());
    let (mut n, mut total) = (0, 0);
    check(f(&mut buf.0, &mut n, &mut total))?;
    if buf.0.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: on success the buffer holds `n` entries of the level asked for, which the
    // callers pair with `T`.
    let all = unsafe { core::slice::from_raw_parts(buf.0.cast::<T>(), n as usize) };
    Ok(all.iter().map(read).collect())
}

/// Whether everyone may write, by a list of access rules in Windows' own short form.
/// `None`: everyone may not even read.
fn everyone(sddl: &str) -> Option<bool> {
    const WRITE: u32 = 0x2; // FILE_WRITE_DATA
    let rules = sddl.split('(').skip(1).map(|r| r.trim_end_matches(')'));
    let mut may = None;
    for r in rules {
        let f: Vec<&str> = r.split(';').collect();
        if f.len() < 6 || f[0] != "A" || f[5] != "WD" {
            continue;
        }
        let write = match f[2].strip_prefix("0x") {
            Some(h) => u32::from_str_radix(h, 16).is_ok_and(|m| m & WRITE != 0),
            // Full, or general rights: all, or to write.
            None => ["FA", "GA", "FW", "GW"].iter().any(|w| f[2].contains(w)),
        };
        may = Some(may.unwrap_or(false) || write);
    }
    may
}

fn sddl(sd: PSECURITY_DESCRIPTOR) -> Option<String> {
    let mut p = PWSTR::null();
    // SAFETY: a descriptor the caller has from Windows; the text is freed once.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut p,
            None,
        )
        .ok()?;
        let s = p.to_string().ok();
        LocalFree(Some(HLOCAL(p.0.cast())));
        s
    }
}

fn folder(kind: SHARE_TYPE) -> bool {
    kind.0 & 0xFF == STYPE_DISKTREE.0
}

/// The folders this PC shares.
pub fn list() -> crate::Result<Vec<Share>> {
    // SAFETY: out-pointers outlive the call; level 502 is SHARE_INFO_502. The strings and the
    // descriptor inside the buffer are valid until it is freed.
    let full = enumerate(
        |buf, n, total| unsafe {
            NetShareEnum(
                PCWSTR::null(),
                502,
                buf,
                MAX_PREFERRED_LENGTH,
                n,
                total,
                None,
            )
        },
        |s: &SHARE_INFO_502| unsafe {
            let sd = s.shi502_security_descriptor;
            let write = match sd.is_invalid() {
                true => Some(false), // Windows' default: everyone may read
                false => sddl(sd).and_then(|s| everyone(&s)),
            };
            (
                folder(s.shi502_type),
                Share {
                    name: text(s.shi502_netname),
                    path: text(s.shi502_path),
                    remark: text(s.shi502_remark),
                    users: s.shi502_current_uses,
                    windows: s.shi502_type.0 & STYPE_SPECIAL.0 != 0,
                    write,
                },
            )
        },
    );
    let all = match full {
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => names(None)?,
        r => r?,
    };
    let mut v: Vec<Share> = all.into_iter().filter(|s| s.0).map(|s| s.1).collect();
    v.sort_by_cached_key(|s| (s.windows, s.name.to_lowercase()));
    Ok(v)
}

/// What a PC shares, by name, and whether it is a folder.
fn names(pc: Option<&str>) -> crate::Result<Vec<(bool, Share)>> {
    let w = pc.map(crate::wide);
    let server = w.as_ref().map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr()));
    // SAFETY: as in `list`, at level 1; a NUL-terminated name, or none.
    enumerate(
        |buf, n, total| unsafe {
            NetShareEnum(server, 1, buf, MAX_PREFERRED_LENGTH, n, total, None)
        },
        |s: &SHARE_INFO_1| unsafe {
            (
                folder(s.shi1_type),
                Share {
                    name: text(s.shi1_netname),
                    path: String::new(),
                    remark: text(s.shi1_remark),
                    users: 0,
                    windows: s.shi1_type.0 & STYPE_SPECIAL.0 != 0,
                    write: None,
                },
            )
        },
    )
}

/// The folders another PC ("\\PC") shares with everybody who may sign in there.
pub fn of(pc: &str) -> crate::Result<Vec<Share>> {
    let v = names(Some(pc))?;
    let mut v: Vec<Share> = v
        .into_iter()
        .filter(|s| s.0 && !s.1.windows)
        .map(|s| s.1)
        .collect();
    v.sort_by_cached_key(|s| s.name.to_lowercase());
    Ok(v)
}

/// Whether a folder may be shared by that name.
pub fn good_name(s: &str) -> bool {
    let odd = |c: char| c.is_control() || "\"/\\[]:|<>+=;,*?".contains(c);
    !s.trim().is_empty() && s.chars().count() <= 80 && !s.chars().any(odd)
}

/// Shares a folder with everyone who may sign in to this PC: to read, or also to change
/// what is in it. What the folder itself allows holds all the same. Administrators only.
pub fn add(name: &str, path: &str, write: bool) -> crate::Result<()> {
    let rights = if write { "0x1301bf" } else { "0x1200a9" };
    let rules = crate::wide(&format!("D:(A;;FA;;;BA)(A;;{rights};;;WD)"));
    let (mut name, mut path) = (crate::wide(name), crate::wide(path));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: NUL-terminated strings that outlive the calls; the descriptor is freed once,
    // after Windows copied it.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(rules.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let s = SHARE_INFO_502 {
            shi502_netname: PWSTR(name.as_mut_ptr()),
            shi502_type: STYPE_DISKTREE,
            shi502_max_uses: u32::MAX,
            shi502_path: PWSTR(path.as_mut_ptr()),
            shi502_security_descriptor: sd,
            ..Default::default()
        };
        let r = NetShareAdd(PCWSTR::null(), 502, (&raw const s).cast(), None);
        LocalFree(Some(HLOCAL(sd.0)));
        check(r)
    }
}

/// Stops sharing a folder; the folder stays. Administrators only.
pub fn remove(name: &str) -> crate::Result<()> {
    let w = crate::wide(name);
    // SAFETY: a NUL-terminated name.
    check(unsafe { NetShareDel(PCWSTR::null(), PCWSTR(w.as_ptr()), None) })
}

/// Who is connected to this PC's folders. Administrators only.
pub fn sessions() -> crate::Result<Vec<Session>> {
    let null = PCWSTR::null();
    // SAFETY: as in `list`; level 1 is SESSION_INFO_1.
    enumerate(
        |buf, n, total| unsafe {
            NetSessionEnum(
                null,
                null,
                null,
                1,
                buf,
                MAX_PREFERRED_LENGTH,
                n,
                total,
                None,
            )
        },
        |s: &SESSION_INFO_1| unsafe {
            Session {
                pc: text(s.sesi1_cname),
                user: text(s.sesi1_username),
                files: s.sesi1_num_opens,
                seconds: s.sesi1_time,
            }
        },
    )
}

/// The files others have open on this PC. Administrators only.
pub fn open_files() -> crate::Result<Vec<Open>> {
    const WRITING: FILE_INFO_FLAGS_PERMISSIONS = FILE_INFO_FLAGS_PERMISSIONS(2 | 4);
    let null = PCWSTR::null();
    // SAFETY: as in `list`; level 3 is FILE_INFO_3.
    enumerate(
        |buf, n, total| unsafe {
            NetFileEnum(
                null,
                null,
                null,
                3,
                buf,
                MAX_PREFERRED_LENGTH,
                n,
                total,
                None,
            )
        },
        |f: &FILE_INFO_3| unsafe {
            Open {
                id: f.fi3_id,
                path: text(f.fi3_pathname),
                user: text(f.fi3_username),
                writing: f.fi3_permissions.0 & WRITING.0 != 0,
            }
        },
    )
}

/// Closes a file that others have open: what they did not save is lost. Administrators only.
pub fn close_file(id: u32) -> crate::Result<()> {
    // SAFETY: a plain call.
    check(unsafe { NetFileClose(PCWSTR::null(), id) })
}

/// Disconnects a PC from this one's folders. Administrators only.
pub fn disconnect(pc: &str, user: &str) -> crate::Result<()> {
    let pc = match pc.starts_with('\\') {
        true => pc.to_string(),
        false => format!(r"\\{pc}"),
    };
    let (pc, user) = (crate::wide(&pc), crate::wide(user));
    // SAFETY: NUL-terminated names.
    check(unsafe { NetSessionDel(PCWSTR::null(), PCWSTR(pc.as_ptr()), PCWSTR(user.as_ptr())) })
}

/// What [`sessions`] and [`open_files`] found, as one text, for a program that may read it to
/// give to one that may not.
pub fn pack(sessions: &[Session], files: &[Open]) -> String {
    let mut s = String::new();
    for x in sessions {
        s.push_str(&format!(
            "session\t{}\t{}\t{}\t{}\n",
            x.pc, x.user, x.files, x.seconds
        ));
    }
    for x in files {
        s.push_str(&format!(
            "file\t{}\t{}\t{}\t{}\n",
            x.id, x.writing, x.user, x.path
        ));
    }
    s
}

pub fn unpack(s: &str) -> (Vec<Session>, Vec<Open>) {
    let (mut sessions, mut files) = (Vec::new(), Vec::new());
    for line in s.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[..] {
            ["session", pc, user, n, t] => sessions.push(Session {
                pc: pc.into(),
                user: user.into(),
                files: n.parse().unwrap_or(0),
                seconds: t.parse().unwrap_or(0),
            }),
            ["file", id, writing, user, path] => {
                let Ok(id) = id.parse() else { continue };
                files.push(Open {
                    id,
                    path: path.into(),
                    user: user.into(),
                    writing: writing == "true",
                });
            }
            _ => {}
        }
    }
    (sessions, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_is_read_from_the_rules() {
        assert_eq!(everyone("D:(A;;FA;;;BA)(A;;0x1200a9;;;WD)"), Some(false));
        assert_eq!(everyone("D:(A;;0x1301bf;;;WD)"), Some(true));
        assert_eq!(everyone("D:(A;;FA;;;WD)"), Some(true));
        assert_eq!(everyone("D:(A;;FR;;;WD)"), Some(false));
        assert_eq!(everyone("D:(A;;FA;;;BA)(D;;FA;;;WD)"), None);
        assert_eq!(everyone(""), None);
    }

    #[test]
    fn lists_travel_as_text() {
        let s = vec![Session {
            pc: "10.0.0.7".into(),
            user: "Anna".into(),
            files: 2,
            seconds: 60,
        }];
        let f = vec![Open {
            id: 7,
            path: r"C:\A file.txt".into(),
            user: "Anna".into(),
            writing: true,
        }];
        assert_eq!(unpack(&pack(&s, &f)), (s, f));
        assert_eq!(unpack("nonsense\nfile\tx\ttrue\ta\tb"), (vec![], vec![]));
    }

    #[test]
    fn names_of_shares() {
        assert!(good_name("Music") && good_name("Anna's files"));
        assert!(!good_name("") && !good_name(r"a\b") && !good_name("a\"b"));
    }

    /// Reads only.
    #[test]
    fn reads_the_shares() {
        eprintln!("{:?}", list().map(|v| v.len()));
    }
}
