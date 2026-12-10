//! The passkeys Windows Hello keeps on this PC: the websites they are for, and removing one.
//! Blocking: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/webauthn/nf-webauthn-webauthngetplatformcredentiallist>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/webauthn/nf-webauthn-webauthndeleteplatformcredential>

use windows::Win32::Networking::WindowsWebServices::{
    WEBAUTHN_GET_CREDENTIALS_OPTIONS, WEBAUTHN_GET_CREDENTIALS_OPTIONS_CURRENT_VERSION,
    WebAuthNDeletePlatformCredential, WebAuthNFreePlatformCredentialList,
    WebAuthNGetApiVersionNumber, WebAuthNGetPlatformCredentialList,
};
use windows::core::{HRESULT, PCWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passkey {
    /// What names it to Windows.
    id: Vec<u8>,
    /// The website or app it signs in to.
    pub place: String,
    /// The account it is for.
    pub user: String,
    /// The user may remove it.
    pub removable: bool,
}

/// `NTE_NOT_FOUND`: there are none.
const NONE: HRESULT = HRESULT(0x8009_0011_u32 as i32);

fn text(p: PCWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string of a list that is not freed yet.
    unsafe { p.to_string() }.unwrap_or_default()
}

pub fn list() -> crate::Result<Vec<Passkey>> {
    // SAFETY: no arguments. Lists came with version 4 of the interface.
    if unsafe { WebAuthNGetApiVersionNumber() } < 4 {
        return Ok(Vec::new());
    }
    let options = WEBAUTHN_GET_CREDENTIALS_OPTIONS {
        dwVersion: WEBAUTHN_GET_CREDENTIALS_OPTIONS_CURRENT_VERSION,
        ..Default::default()
    };
    // SAFETY: the options are complete and outlive the call.
    let all = match unsafe { WebAuthNGetPlatformCredentialList(&options) } {
        Ok(all) if all.is_null() => return Ok(Vec::new()),
        Ok(all) => all,
        Err(e) if e.code() == NONE => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    // SAFETY: the list has as many entries as it says, each with the parts its pointers say,
    // until it is freed below; nothing of it is kept.
    unsafe {
        for i in 0..(*all).cCredentialDetails as usize {
            let Some(c) = (*(*all).ppCredentialDetails.add(i)).as_ref() else {
                continue;
            };
            if c.pbCredentialID.is_null() {
                continue;
            }
            let id = core::slice::from_raw_parts(c.pbCredentialID, c.cbCredentialID as usize);
            out.push(Passkey {
                id: id.to_vec(),
                place: c
                    .pRpInformation
                    .as_ref()
                    .map_or_else(String::new, |r| text(r.pwszId)),
                user: c.pUserInformation.as_ref().map_or_else(String::new, |u| {
                    match text(u.pwszDisplayName) {
                        n if n.is_empty() => text(u.pwszName),
                        n => n,
                    }
                }),
                removable: c.bRemovable.as_bool(),
            });
        }
        WebAuthNFreePlatformCredentialList(all);
    }
    out.sort_by_key(|p| p.place.to_lowercase());
    Ok(out)
}

/// Removes it for good.
pub fn remove(p: &Passkey) -> crate::Result<()> {
    // SAFETY: the id and its length go together.
    unsafe { WebAuthNDeletePlatformCredential(&p.id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only; prints nothing of what it found.
    #[test]
    #[ignore]
    fn reads_this_user() {
        let l = list().expect("the list can be read");
        println!("{} passkeys", l.len());
    }
}
