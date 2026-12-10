//! The signed-in account and the others on this PC, the signed-in one's password and name.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netusergetinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netuserenum>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getusernamew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netuserchangepassword>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netusersetinfo>

use windows::Win32::NetworkManagement::NetManagement::{
    FILTER_NORMAL_ACCOUNT, MAX_PREFERRED_LENGTH, NetApiBufferFree, NetUserChangePassword,
    NetUserEnum, NetUserGetInfo, NetUserSetInfo, UF_ACCOUNTDISABLE, USER_INFO_2, USER_INFO_24,
    USER_INFO_1011, USER_PRIV_ADMIN,
};
use windows::Win32::System::WindowsProgramming::GetUserNameW;
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// The name used to sign in.
    pub name: String,
    pub full_name: String,
    pub admin: bool,
    /// The Microsoft account behind it, for the signed-in account.
    pub online: Option<String>,
}

/// Memory the Net functions returned.
pub(crate) struct NetBuffer(pub(crate) *mut u8);

impl Drop for NetBuffer {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a Net function and is freed once.
        unsafe { NetApiBufferFree(Some(self.0 as *const _)) };
    }
}

pub(crate) fn text(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string in a Net buffer that is still alive.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// The name the user signed in with.
pub fn user_name() -> String {
    let mut buf = [0u16; 257];
    let mut n = buf.len() as u32;
    // SAFETY: the buffer holds `n` characters; `n` outlives the call.
    match unsafe { GetUserNameW(Some(PWSTR(buf.as_mut_ptr())), &mut n) } {
        Ok(()) => String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]),
        Err(_) => String::new(),
    }
}

/// The signed-in account's security identifier ("S-1-5-21-..."), which names its folder in
/// each drive's Recycle Bin.
/// <https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation>
/// <https://learn.microsoft.com/en-us/windows/win32/secauthz/sid-components>
pub fn user_sid() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, SID, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut buf = [0u64; 64];
    let mut len = 0u32;
    // SAFETY: the token is ours and closed once. `buf` holds 512 bytes, as passed, aligned
    // for TOKEN_USER; on success it starts with one, whose SID points inside `buf` and has
    // as many subauthorities as it says.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid.0 as *const SID;
        let authority = (*sid)
            .IdentifierAuthority
            .Value
            .iter()
            .fold(0u64, |n, b| n << 8 | u64::from(*b));
        let mut s = format!("S-{}-{authority}", (*sid).Revision);
        let parts = (&raw const (*sid).SubAuthority) as *const u32;
        for i in 0..(*sid).SubAuthorityCount as usize {
            s.push_str(&format!("-{}", parts.add(i).read()));
        }
        Some(s)
    }
}

/// The accounts people can sign in with: the signed-in one first.
pub fn list() -> Vec<Account> {
    let me = user_name();
    let mut v = Vec::new();
    let mut buf = NetBuffer(core::ptr::null_mut());
    let (mut read, mut total) = (0, 0);
    // SAFETY: out-pointers outlive the call; the buffer is freed by NetBuffer.
    let r = unsafe {
        NetUserEnum(
            PCWSTR::null(),
            2,
            FILTER_NORMAL_ACCOUNT,
            &mut buf.0,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            None,
        )
    };
    if r == 0 && !buf.0.is_null() {
        // SAFETY: on success the buffer holds `read` USER_INFO_2 entries.
        let users =
            unsafe { core::slice::from_raw_parts(buf.0.cast::<USER_INFO_2>(), read as usize) };
        for u in users {
            if u.usri2_flags.0 & UF_ACCOUNTDISABLE.0 != 0 {
                continue;
            }
            let name = text(u.usri2_name);
            v.push(Account {
                online: (name.eq_ignore_ascii_case(&me))
                    .then(|| online(&name))
                    .flatten(),
                full_name: text(u.usri2_full_name),
                admin: u.usri2_priv == USER_PRIV_ADMIN,
                name,
            });
        }
    }
    if v.iter().all(|a| !a.name.eq_ignore_ascii_case(&me)) {
        // A work account is not among the PC's own.
        v.push(Account {
            name: me.clone(),
            full_name: String::new(),
            admin: false,
            online: None,
        });
    }
    v.sort_by_key(|a| (!a.name.eq_ignore_ascii_case(&me), a.name.to_lowercase()));
    v
}

/// The Microsoft account linked to a local one.
fn online(name: &str) -> Option<String> {
    let w = crate::wide(name);
    let mut buf = NetBuffer(core::ptr::null_mut());
    // SAFETY: NUL-terminated name; the buffer is freed by NetBuffer.
    let r = unsafe { NetUserGetInfo(PCWSTR::null(), PCWSTR(w.as_ptr()), 24, &mut buf.0) };
    if r != 0 || buf.0.is_null() {
        return None;
    }
    // SAFETY: on success the buffer holds one USER_INFO_24.
    let i = unsafe { &*buf.0.cast::<USER_INFO_24>() };
    (i.usri24_internet_identity.as_bool()).then(|| text(i.usri24_internet_principal_name))
}

/// What the Net functions' errors mean here.
pub(crate) fn said(code: u32) -> Result<(), String> {
    Err(match code {
        0 => return Ok(()),
        5 => "Windows doesn't allow it (it needs an administrator)".into(),
        86 => "the password now is not right".into(),
        1327 => "this account may not change it".into(),
        // NERR_BadUsername, NERR_UserNotFound, NERR_GroupExists, NERR_UserExists,
        // NERR_LastAdmin.
        2202 => "the name can't be used".into(),
        2221 => "there is no such account any more".into(),
        2223 | 2224 => "somebody or something has that name already".into(),
        2452 => "it is the only administrator of this PC".into(),
        // NERR_PasswordTooShort: also when it is not complex, or new, enough.
        2245 => "the new one is too short, too simple or was used before".into(),
        n => windows::Win32::Foundation::WIN32_ERROR(n)
            .to_hresult()
            .message(),
    })
}

/// Changes the signed-in account's password.
pub fn change_password(old: &str, new: &str) -> Result<(), String> {
    let me = crate::wide(&user_name());
    let (old, new) = (crate::wide(old), crate::wide(new));
    // SAFETY: NUL-terminated strings that outlive the call; no domain is this PC's accounts.
    said(unsafe {
        NetUserChangePassword(
            PCWSTR::null(),
            PCWSTR(me.as_ptr()),
            PCWSTR(old.as_ptr()),
            PCWSTR(new.as_ptr()),
        )
    })
}

/// Changes the name shown for the signed-in account.
pub fn set_full_name(name: &str) -> Result<(), String> {
    let me = crate::wide(&user_name());
    let mut name = crate::wide(name.trim());
    let info = USER_INFO_1011 {
        usri1011_full_name: PWSTR(name.as_mut_ptr()),
    };
    // SAFETY: level 1011 takes a USER_INFO_1011; it and its string outlive the call.
    said(unsafe {
        NetUserSetInfo(
            PCWSTR::null(),
            PCWSTR(me.as_ptr()),
            1011,
            (&info as *const USER_INFO_1011).cast(),
            None,
        )
    })
}

#[cfg(test)]
mod tests {
    /// Counts only: names are not printed.
    #[test]
    #[ignore = "reads this machine's accounts"]
    fn lists_accounts() {
        let v = super::list();
        println!(
            "{} accounts, {} admin",
            v.len(),
            v.iter().filter(|a| a.admin).count()
        );
        assert!(!v.is_empty());
    }
}
