//! What Windows' Credential Manager keeps for the signed-in user: names for websites, apps and
//! servers. The passwords themselves are never read here: the list leaves them where they are,
//! and what is written goes to Windows and is wiped. Only secrets that CrowShell itself put
//! there are read again ([`own`]).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credenumeratew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-creddeletew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw>

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_PERSIST_SESSION, CRED_TYPE, CRED_TYPE_DOMAIN_CERTIFICATE,
    CRED_TYPE_DOMAIN_EXTENDED, CRED_TYPE_DOMAIN_PASSWORD, CRED_TYPE_GENERIC,
    CRED_TYPE_GENERIC_CERTIFICATE, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// For a server or a network drive: Windows signs in with it by itself.
    Windows,
    /// An app's own.
    Generic,
    /// A certificate or smart card.
    Certificate,
    Other,
}

impl Kind {
    fn of(t: CRED_TYPE) -> Self {
        match t {
            CRED_TYPE_GENERIC => Kind::Generic,
            CRED_TYPE_DOMAIN_PASSWORD | CRED_TYPE_DOMAIN_EXTENDED => Kind::Windows,
            CRED_TYPE_DOMAIN_CERTIFICATE | CRED_TYPE_GENERIC_CERTIFICATE => Kind::Certificate,
            _ => Kind::Other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// What it is for.
    pub target: String,
    pub user: String,
    pub kind: Kind,
    /// Windows' number for the kind, for [`remove`].
    raw: u32,
    /// FILETIME (UTC).
    pub changed: u64,
    /// Gone when the user signs out.
    pub session: bool,
}

fn text(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string in the list, which is still alive.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// Everything saved, by name.
pub fn list() -> crate::Result<Vec<Saved>> {
    let mut n = 0u32;
    let mut all: *mut *mut CREDENTIALW = core::ptr::null_mut();
    // SAFETY: out-pointers to locals; on success `all` is an array of `n` pointers to valid
    // structures, read before they are freed together, once.
    let mut v: Vec<Saved> = unsafe {
        match CredEnumerateW(PCWSTR::null(), None, &mut n, &mut all) {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(Vec::new()),
            r => r?,
        }
        let list = core::slice::from_raw_parts(all, n as usize);
        let v = list
            .iter()
            .map(|c| {
                let c = &**c;
                Saved {
                    target: text(c.TargetName),
                    user: text(c.UserName),
                    kind: Kind::of(c.Type),
                    raw: c.Type.0,
                    changed: u64::from(c.LastWritten.dwHighDateTime) << 32
                        | u64::from(c.LastWritten.dwLowDateTime),
                    session: c.Persist == CRED_PERSIST_SESSION,
                }
            })
            .collect();
        CredFree(all as *const _);
        v
    };
    v.sort_by_cached_key(|s| s.target.to_lowercase());
    Ok(v)
}

/// Windows forgets it.
pub fn remove(s: &Saved) -> crate::Result<()> {
    let target = crate::wide(&s.target);
    // SAFETY: a NUL-terminated name.
    unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE(s.raw), None) }
}

/// Saves one; of the same name and kind it takes the place.
pub fn add(kind: Kind, target: &str, user: &str, password: &str) -> crate::Result<()> {
    let mut target = crate::wide(target.trim());
    let mut user = crate::wide(user.trim());
    let mut secret: Vec<u16> = password.encode_utf16().collect();
    let c = CREDENTIALW {
        Type: match kind {
            Kind::Generic => CRED_TYPE_GENERIC,
            _ => CRED_TYPE_DOMAIN_PASSWORD,
        },
        TargetName: PWSTR(target.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlobSize: (secret.len() * 2) as u32,
        CredentialBlob: secret.as_mut_ptr().cast(),
        Persist: CRED_PERSIST_ENTERPRISE,
        ..Default::default()
    };
    // SAFETY: the structure, its NUL-terminated strings and the bytes it names outlive the
    // call.
    let r = unsafe { CredWriteW(&c, 0) };
    wipe(&mut secret);
    r
}

/// What CrowShell's own secrets are called, followed by what each is for.
const OURS: &str = "CrowShell: ";

/// Keeps a secret of CrowShell's own, or (`None`) forgets it.
pub fn set_own(name: &str, secret: Option<&str>) -> crate::Result<()> {
    let target = format!("{OURS}{name}");
    if let Some(s) = secret {
        return add(Kind::Generic, &target, "CrowShell", s);
    }
    let target = crate::wide(&target);
    // SAFETY: a NUL-terminated name.
    match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        r => r,
    }
}

/// A secret [`set_own`] kept.
/// <https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw>
pub fn own(name: &str) -> Option<String> {
    let target = crate::wide(&format!("{OURS}{name}"));
    let mut p: *mut CREDENTIALW = core::ptr::null_mut();
    // SAFETY: a NUL-terminated name and an out-pointer to a local; on success it points at a
    // valid structure with `CredentialBlobSize` bytes of UTF-16 ([`add`] wrote them), read
    // before it is freed, once.
    unsafe {
        CredReadW(
            PCWSTR(target.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            (&raw mut p).cast(),
        )
        .ok()?;
        let c = &*p;
        let mut units: Vec<u16> = match c.CredentialBlob.is_null() {
            true => Vec::new(),
            false => core::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect(),
        };
        let s = String::from_utf16_lossy(&units);
        wipe(&mut units);
        CredFree(p as *const _);
        Some(s)
    }
}

/// Overwrites what was secret.
pub(crate) fn wipe(secret: &mut [u16]) {
    for c in secret {
        // SAFETY: a valid reference; volatile, so that it is really written.
        unsafe { core::ptr::write_volatile(c, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts only: names are not printed.
    #[test]
    #[ignore = "reads what this user saved"]
    fn lists_what_is_saved() {
        let v = list().unwrap();
        let of = |k| v.iter().filter(|s| s.kind == k).count();
        println!(
            "{} generic, {} Windows",
            of(Kind::Generic),
            of(Kind::Windows)
        );
    }

    #[test]
    fn kinds() {
        assert_eq!(Kind::of(CRED_TYPE_GENERIC), Kind::Generic);
        assert_eq!(Kind::of(CRED_TYPE_DOMAIN_PASSWORD), Kind::Windows);
        assert_eq!(Kind::of(CRED_TYPE(99)), Kind::Other);
        let mut s = [1u16, 2];
        wipe(&mut s);
        assert_eq!(s, [0, 0]);
    }
}
