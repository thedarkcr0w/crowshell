//! Who may do what with a file or folder: its owner and its access rules, in words, and
//! changing one account's rule. Reading never changes anything; [`set`] may take a while for a
//! folder (Windows passes the rule on to what is in it): worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getnamedsecurityinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-setentriesinaclw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-setnamedsecurityinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/file-security-and-access-rights>

use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, DENY_ACCESS, EXPLICIT_ACCESS_W,
    GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, REVOKE_ACCESS, SE_FILE_OBJECT, SET_ACCESS,
    SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, GetSecurityDescriptorControl,
    INHERIT_ONLY_ACE, INHERITED_ACE, LookupAccountNameW, LookupAccountSidW, NO_INHERITANCE,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SID_NAME_USE,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows::core::{PCWSTR, PWSTR};

/// An account (a user or a group).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// "Administrators", or the SID when nobody knows its name.
    pub name: String,
    /// "BUILTIN", "NT AUTHORITY", the PC's name; may be empty.
    pub domain: String,
    pub sid: String,
}

/// One access rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub who: Account,
    /// Otherwise it denies.
    pub allow: bool,
    pub mask: u32,
    /// It comes from the folder above.
    pub inherited: bool,
    /// It is only for what is in the folder.
    pub below_only: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Security {
    pub owner: Option<Account>,
    pub rules: Vec<Rule>,
    /// Rules of the folder above don't count here.
    pub protected: bool,
    /// Without any list of rules everyone may do everything.
    pub open: bool,
}

/// What an account may be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Change,
    Full,
    /// May not do anything.
    Deny,
    /// No rule of its own.
    Nothing,
}

const FULL: u32 = 0x001F_01FF;
const MODIFY: u32 = 0x0013_01BF;
const READ_EXECUTE: u32 = 0x0012_00A9;
const READ: u32 = 0x0012_0089;
const WRITE: u32 = 0x0012_0116;

/// What a rule's rights are called. (Pure; unit tested.)
pub fn words(mask: u32) -> &'static str {
    // Rights given in general terms, as folder rules for what is in them often are.
    let mask = match mask {
        m if m & 0x1000_0000 != 0 => FULL,
        m if m & 0x8000_0000 != 0 && m & 0x4000_0000 != 0 => MODIFY,
        m if m & 0x8000_0000 != 0 => READ_EXECUTE,
        m => m,
    };
    let has = |all: u32| mask & all == all;
    // Reading the attributes and synchronizing come with everything.
    if has(FULL) {
        "Full control"
    } else if has(MODIFY) {
        "Change: read, write and delete"
    } else if has(READ_EXECUTE) && has(WRITE) {
        "Read, run and write"
    } else if has(READ_EXECUTE) {
        "Read and run"
    } else if has(READ) && has(WRITE) {
        "Read and write"
    } else if has(READ) {
        "Read"
    } else if has(WRITE) {
        "Write"
    } else {
        "Some special rights"
    }
}

/// A SID's account.
pub(crate) fn account(sid: PSID) -> Account {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut n, mut d) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: a valid SID (from a security descriptor Windows gave, or converted by it); the
    // buffers and their lengths are passed together.
    let known = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut kind,
        )
    }
    .is_ok();
    let text = |b: &[u16]| {
        let n = b.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&b[..n])
    };
    let mut s = PWSTR::null();
    // SAFETY: a valid SID; the string is ours, read once and freed once.
    let sid = unsafe {
        match ConvertSidToStringSidW(sid, &mut s) {
            Ok(()) => {
                let t = s.to_string().unwrap_or_default();
                LocalFree(Some(HLOCAL(s.0.cast())));
                t
            }
            Err(_) => String::new(),
        }
    };
    Account {
        name: if known { text(&name) } else { sid.clone() },
        domain: text(&domain),
        sid,
    }
}

/// The account with a SID such as "S-1-5-32-544", when somebody knows its name.
pub fn by_sid(sid: &str) -> Option<Account> {
    let w = crate::wide(sid);
    let mut p = PSID::default();
    // SAFETY: NUL-terminated; the out-pointer is a local.
    unsafe { ConvertStringSidToSidW(PCWSTR(w.as_ptr()), &mut p) }.ok()?;
    let a = account(p);
    // SAFETY: allocated for us by ConvertStringSidToSidW, freed once.
    unsafe { LocalFree(Some(HLOCAL(p.0))) };
    (a.name != a.sid).then_some(a)
}

/// The account with a name such as "Guests" or "PC\Anna".
pub fn find(name: &str) -> crate::Result<Account> {
    let w = crate::wide(name.trim());
    let mut sid = [0u64; 16];
    let mut domain = [0u16; 256];
    let (mut n, mut d) = (size_of_val(&sid) as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    let at = PSID(sid.as_mut_ptr().cast());
    // SAFETY: NUL-terminated name; the buffers (aligned for a SID, and longer than any) and
    // their lengths are passed together.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(w.as_ptr()),
            Some(at),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut kind,
        )?;
    }
    Ok(account(at))
}

/// What `path` has, and its list of rules, which is inside the descriptor.
struct Descriptor {
    sd: PSECURITY_DESCRIPTOR,
    owner: PSID,
    dacl: *mut ACL,
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: GetNamedSecurityInfoW allocated it for us; freed once.
        unsafe { LocalFree(Some(HLOCAL(self.sd.0))) };
    }
}

fn descriptor(path: &Path) -> crate::Result<Descriptor> {
    let w = crate::wide(&path.to_string_lossy());
    let mut out = Descriptor {
        sd: PSECURITY_DESCRIPTOR::default(),
        owner: PSID::default(),
        dacl: core::ptr::null_mut(),
    };
    // SAFETY: NUL-terminated path; out-pointers outlive the call; what they point to lives
    // as long as the descriptor, which `out` frees.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut out.owner),
            None,
            Some(&mut out.dacl),
            None,
            &mut out.sd,
        )
    };
    match r {
        ERROR_SUCCESS => Ok(out),
        e => Err(e.to_hresult().into()),
    }
}

pub fn read(path: &Path) -> crate::Result<Security> {
    let d = descriptor(path)?;
    let mut out = Security {
        owner: (!d.owner.is_invalid()).then(|| account(d.owner)),
        open: d.dacl.is_null(),
        ..Default::default()
    };
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: the descriptor, its list and the entries in it stay valid while `d` lives; an
    // entry is at least a header, and the two types read further are the ones that go on with
    // a mask and a SID.
    unsafe {
        if GetSecurityDescriptorControl(d.sd, &mut control, &mut revision).is_ok() {
            out.protected = control & SE_DACL_PROTECTED.0 != 0;
        }
        if d.dacl.is_null() {
            return Ok(out);
        }
        let mut size = ACL_SIZE_INFORMATION::default();
        GetAclInformation(
            d.dacl,
            (&raw mut size).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )?;
        for i in 0..size.AceCount {
            let mut ace = core::ptr::null_mut();
            if GetAce(d.dacl, i, &mut ace).is_err() {
                continue;
            }
            let header = &*ace.cast::<ACE_HEADER>();
            // ACCESS_ALLOWED_ACE_TYPE and ACCESS_DENIED_ACE_TYPE, which look the same.
            if header.AceType > 1 {
                continue;
            }
            let rule = ace.cast::<ACCESS_ALLOWED_ACE>();
            let flags = u32::from(header.AceFlags);
            out.rules.push(Rule {
                who: account(PSID((&raw mut (*rule).SidStart).cast())),
                allow: header.AceType == 0,
                mask: (*rule).Mask,
                inherited: flags & INHERITED_ACE.0 != 0,
                below_only: flags & INHERIT_ONLY_ACE.0 != 0,
            });
        }
    }
    Ok(out)
}

/// Gives a folder (and what is and will be in it) these rules alone, none from the folder above:
/// the system and administrators all, every user reading only. For what a program the system
/// runs reads, which no user may change. Needs an administrator.
/// <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
pub fn admins_only(path: &Path) -> crate::Result<()> {
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    let sddl = crate::wide("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)");
    let w = crate::wide(&path.to_string_lossy());
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: NUL-terminated strings; the descriptor is ours, its list read from it while it
    // lives, and it is freed once.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let (mut present, mut defaulted) = (Default::default(), Default::default());
        let mut dacl: *mut ACL = core::ptr::null_mut();
        let got = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let r = match got {
            Ok(()) => SetNamedSecurityInfoW(
                PCWSTR(w.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            ),
            Err(e) => {
                LocalFree(Some(HLOCAL(sd.0)));
                return Err(e);
            }
        };
        LocalFree(Some(HLOCAL(sd.0)));
        r.ok()
    }
}

/// Gives an account a rule of its own for `path`, in place of the one it has.
pub fn set(path: &Path, who: &Account, access: Access) -> crate::Result<()> {
    let d = descriptor(path)?;
    let text = crate::wide(&who.sid);
    let mut sid = PSID::default();
    let (rights, mode) = match access {
        Access::Read => (READ_EXECUTE, SET_ACCESS),
        Access::Change => (MODIFY, SET_ACCESS),
        Access::Full => (FULL, SET_ACCESS),
        Access::Deny => (FULL, DENY_ACCESS),
        Access::Nothing => (0, REVOKE_ACCESS),
    };
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: NUL-terminated strings; the SID converted here and the list made here are ours
    // and freed once; the old list lives as long as `d`.
    unsafe {
        ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &mut sid)?;
        let entry = |mode| EXPLICIT_ACCESS_W {
            grfAccessPermissions: rights,
            grfAccessMode: mode,
            grfInheritance: if path.is_dir() {
                SUB_CONTAINERS_AND_OBJECTS_INHERIT
            } else {
                NO_INHERITANCE
            },
            Trustee: TRUSTEE_W {
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                // The form says that this is a SID.
                ptstrName: PWSTR(sid.0.cast()),
                ..Default::default()
            },
        };
        let mut list: *mut ACL = core::ptr::null_mut();
        let old = (!d.dacl.is_null()).then_some(d.dacl as *const ACL);
        // Whatever rule it has goes first: a "deny" would stay beside the new one.
        let entries: &[EXPLICIT_ACCESS_W] = if mode == REVOKE_ACCESS {
            &[entry(REVOKE_ACCESS)]
        } else {
            &[entry(REVOKE_ACCESS), entry(mode)]
        };
        let mut r = SetEntriesInAclW(Some(entries), old, &mut list);
        if r == ERROR_SUCCESS {
            r = SetNamedSecurityInfoW(
                PCWSTR(w.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(list),
                None,
            );
            LocalFree(Some(HLOCAL(list.cast())));
        }
        LocalFree(Some(HLOCAL(sid.0)));
        match r {
            ERROR_SUCCESS => Ok(()),
            e => Err(e.to_hresult().into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_in_words() {
        assert_eq!(words(FULL), "Full control");
        assert_eq!(words(MODIFY), "Change: read, write and delete");
        assert_eq!(words(READ_EXECUTE), "Read and run");
        assert_eq!(words(READ_EXECUTE | WRITE), "Read, run and write");
        assert_eq!(words(0x1000_0000), "Full control");
        assert_eq!(words(0x8000_0000), "Read and run");
        assert_eq!(words(4), "Some special rights");
    }

    /// Reads and changes the rules of a file in a temp folder.
    #[test]
    fn rules_there_and_back() {
        let f = std::env::temp_dir().join(format!("crow-acl-{}.txt", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        let before = read(&f).unwrap();
        assert!(before.owner.is_some() && !before.rules.is_empty());
        let guests = Account {
            name: "Guests".into(),
            domain: "BUILTIN".into(),
            sid: "S-1-5-32-546".into(),
        };
        let own = |s: &Security| {
            let mut rules = s.rules.iter();
            rules
                .find(|r| r.who.sid == guests.sid && !r.inherited)
                .cloned()
        };
        set(&f, &guests, Access::Deny).unwrap();
        assert!(!own(&read(&f).unwrap()).unwrap().allow);
        set(&f, &guests, Access::Read).unwrap();
        let now = own(&read(&f).unwrap()).unwrap();
        assert!(now.allow && words(now.mask) == "Read and run", "{now:?}");
        set(&f, &guests, Access::Nothing).unwrap();
        let after = read(&f).unwrap();
        assert_eq!(own(&after), None);
        assert_eq!(after.rules, before.rules);
        assert!(find(&before.owner.unwrap().name).is_ok());
        let _ = std::fs::remove_file(&f);
    }
}
