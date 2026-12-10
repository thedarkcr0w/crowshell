//! The accounts of this PC, all of them, and what an administrator may do with them: adding,
//! changing and removing. Reading needs no rights; every change does, and is refused here too
//! when it would lock everybody out ([`may`]). Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netuseradd>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netusersetinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netuserdel>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/ns-lmaccess-user_info_4>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netlocalgroupaddmembers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netusergetlocalgroups>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-deleteprofilew>
//! - <https://learn.microsoft.com/en-us/windows-server/identity/ad-ds/manage/understand-security-identifiers>

use windows::Win32::NetworkManagement::NetManagement::{
    FILTER_NORMAL_ACCOUNT, LOCALGROUP_INFO_1, LOCALGROUP_MEMBERS_INFO_0, LOCALGROUP_USERS_INFO_0,
    MAX_PREFERRED_LENGTH, NetLocalGroupAddMembers, NetLocalGroupDelMembers, NetLocalGroupEnum,
    NetUserAdd, NetUserDel, NetUserEnum, NetUserGetInfo, NetUserGetLocalGroups, NetUserSetInfo,
    UF_ACCOUNTDISABLE, UF_DONT_EXPIRE_PASSWD, UF_LOCKOUT, UF_NORMAL_ACCOUNT, UF_PASSWD_NOTREQD,
    UF_SCRIPT, USER_ACCOUNT_FLAGS, USER_INFO_0, USER_INFO_1, USER_INFO_4, USER_INFO_24,
    USER_INFO_1003, USER_INFO_1008, USER_INFO_1011, USER_PRIV_ADMIN, USER_PRIV_USER,
};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::PSID;
use windows::Win32::UI::Shell::DeleteProfileW;
use windows::core::{PCWSTR, PWSTR};

use crate::account::{NetBuffer, said, text, user_name};
use crate::credentials::wipe;

/// Windows' own groups, whatever they are called in its language.
const ADMINISTRATORS: &str = "S-1-5-32-544";
const USERS: &str = "S-1-5-32-545";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    /// The name used to sign in.
    pub name: String,
    pub full_name: String,
    pub sid: String,
    /// The signed-in one.
    pub me: bool,
    pub admin: bool,
    /// May not sign in.
    pub disabled: bool,
    /// Too many wrong passwords.
    pub locked: bool,
    /// One of Windows' own (Administrator, Guest and the like).
    pub built_in: bool,
    /// The Microsoft (or work) account behind it, and whose it is.
    pub online: Option<(String, String)>,
    /// Seconds since 1970, if ever.
    pub last_sign_in: Option<u64>,
    /// Must choose a new password when signing in.
    pub must_change: bool,
    /// Windows accepts an empty password.
    pub may_be_empty: bool,
    pub groups: Vec<String>,
}

impl Person {
    pub fn shown(&self) -> &str {
        match self.full_name.is_empty() {
            true => &self.name,
            false => &self.full_name,
        }
    }
}

/// What could be done to an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    MakeStandard,
    Disable,
    Remove,
    Rename,
    /// Its password is replaced, without the old one.
    Password,
}

/// Whether `change` may be done to `who`, or why not. (Pure; unit tested.)
pub fn may(all: &[Person], who: &Person, change: Change) -> Result<(), &'static str> {
    use Change::*;
    if who.built_in && matches!(change, Remove | Rename) {
        return Err("It is one of Windows' own accounts: it can only be turned off");
    }
    if who.me && matches!(change, MakeStandard | Disable | Remove) {
        return Err("It is the account you are signed in with: another administrator can do that");
    }
    if who.online.is_some() && matches!(change, Password) {
        return Err("It is a Microsoft account: its password is changed on the web");
    }
    let others = all
        .iter()
        .any(|p| p.name != who.name && p.admin && !p.disabled);
    if who.admin && !who.disabled && !others && matches!(change, MakeStandard | Disable | Remove) {
        return Err("It is the only administrator of this PC");
    }
    Ok(())
}

/// Whether an account may have this name, or why not. (Pure; unit tested.)
/// <https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/ns-lmaccess-user_info_1>
pub fn good_name(name: &str) -> Result<(), &'static str> {
    let n = name.trim();
    if n.is_empty() || n.chars().all(|c| c == '.' || c == ' ') {
        return Err("Type a name");
    }
    if n.encode_utf16().count() > 20 {
        return Err("The name can be 20 letters long at most");
    }
    if n.ends_with('.')
        || n.chars()
            .any(|c| c.is_control() || r#""/\[]:;|=,+*?<>@"#.contains(c))
    {
        return Err("The name can't have \" / \\ [ ] : ; | = , + * ? < > @ in it");
    }
    Ok(())
}

/// Names that the Net functions return.
fn names(level: u32, f: impl Fn(u32, *mut *mut u8, *mut u32, *mut u32) -> u32) -> Vec<String> {
    let mut buf = NetBuffer(core::ptr::null_mut());
    let (mut read, mut total) = (0, 0);
    let r = f(level, &mut buf.0, &mut read, &mut total);
    if r != 0 || buf.0.is_null() {
        return Vec::new();
    }
    // SAFETY: the structures of these levels, of which there are `read`, are one pointer to
    // a string in the same buffer.
    let list = unsafe { core::slice::from_raw_parts(buf.0.cast::<PWSTR>(), read as usize) };
    list.iter().map(|p| text(*p)).collect()
}

const _: () = assert!(
    size_of::<USER_INFO_0>() == size_of::<PWSTR>()
        && size_of::<LOCALGROUP_USERS_INFO_0>() == size_of::<PWSTR>()
);

/// Every account, the signed-in one first, those that may not sign in last.
pub fn list() -> Vec<Person> {
    let all = names(0, |level, buf, read, total| {
        // SAFETY: out-pointers to locals; `names` frees the buffer.
        unsafe {
            NetUserEnum(
                PCWSTR::null(),
                level,
                FILTER_NORMAL_ACCOUNT,
                buf,
                MAX_PREFERRED_LENGTH,
                read,
                total,
                None,
            )
        }
    });
    let me = user_name();
    let mut v: Vec<Person> = all.iter().filter_map(|n| read(n, &me)).collect();
    v.sort_by_cached_key(|p| (!p.me, p.disabled, p.shown().to_lowercase()));
    v
}

/// What the Net functions know of one account at a level.
fn info(name: &str, level: u32) -> Result<NetBuffer, String> {
    let w = crate::wide(name);
    let mut buf = NetBuffer(core::ptr::null_mut());
    // SAFETY: NUL-terminated name; the buffer is freed by NetBuffer.
    said(unsafe { NetUserGetInfo(PCWSTR::null(), PCWSTR(w.as_ptr()), level, &mut buf.0) })?;
    match buf.0.is_null() {
        true => Err("Windows doesn't say".into()),
        false => Ok(buf),
    }
}

fn read(name: &str, me: &str) -> Option<Person> {
    let buf = info(name, 4).ok()?;
    // SAFETY: level 4 is one USER_INFO_4, alive as long as `buf`.
    let i = unsafe { &*buf.0.cast::<USER_INFO_4>() };
    let has = |f: USER_ACCOUNT_FLAGS| i.usri4_flags.0 & f.0 != 0;
    let sid = match i.usri4_user_sid.is_invalid() {
        true => String::new(),
        false => crate::security::account(i.usri4_user_sid).sid,
    };
    Some(Person {
        me: name.eq_ignore_ascii_case(me),
        full_name: text(i.usri4_full_name),
        admin: i.usri4_priv == USER_PRIV_ADMIN,
        disabled: has(UF_ACCOUNTDISABLE),
        locked: has(UF_LOCKOUT),
        built_in: built_in(&sid),
        online: online(name),
        last_sign_in: (i.usri4_last_logon != 0).then_some(u64::from(i.usri4_last_logon)),
        must_change: i.usri4_password_expired != 0,
        may_be_empty: has(UF_PASSWD_NOTREQD),
        groups: groups_of(name),
        name: name.into(),
        sid,
    })
}

/// Accounts Windows makes have numbers below 1000.
fn built_in(sid: &str) -> bool {
    let n = sid.rsplit('-').next().and_then(|n| n.parse::<u32>().ok());
    n.is_some_and(|n| n < 1000)
}

/// Whether the signed-in account is the one called Administrator when Windows was set up,
/// which Windows doesn't ask before it lets a program change things.
pub fn is_the_administrator() -> bool {
    crate::account::user_sid().is_some_and(|s| s.ends_with("-500"))
}

fn online(name: &str) -> Option<(String, String)> {
    let buf = info(name, 24).ok()?;
    // SAFETY: level 24 is one USER_INFO_24, alive as long as `buf`.
    let i = unsafe { &*buf.0.cast::<USER_INFO_24>() };
    i.usri24_internet_identity.as_bool().then(|| {
        (
            text(i.usri24_internet_principal_name),
            text(i.usri24_internet_provider_name),
        )
    })
}

fn groups_of(name: &str) -> Vec<String> {
    let w = crate::wide(name);
    let mut v = names(0, |level, buf, read, total| {
        // SAFETY: NUL-terminated name; out-pointers to locals; `names` frees the buffer.
        unsafe {
            NetUserGetLocalGroups(
                PCWSTR::null(),
                PCWSTR(w.as_ptr()),
                level,
                0, // only those it is in itself
                buf,
                MAX_PREFERRED_LENGTH,
                read,
                total,
            )
        }
    });
    v.sort_by_cached_key(|g| g.to_lowercase());
    v
}

/// A group of this PC, and what it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub about: String,
}

/// The groups of this PC, by name.
pub fn groups() -> Vec<Group> {
    let mut buf = NetBuffer(core::ptr::null_mut());
    let (mut read, mut total) = (0, 0);
    // SAFETY: out-pointers outlive the call; the buffer is freed by NetBuffer.
    let r = unsafe {
        NetLocalGroupEnum(
            PCWSTR::null(),
            1,
            &mut buf.0,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            None,
        )
    };
    if r != 0 || buf.0.is_null() {
        return Vec::new();
    }
    // SAFETY: on success the buffer holds `read` LOCALGROUP_INFO_1 entries.
    let list =
        unsafe { core::slice::from_raw_parts(buf.0.cast::<LOCALGROUP_INFO_1>(), read as usize) };
    let mut v: Vec<Group> = list
        .iter()
        .map(|g| Group {
            name: text(g.lgrpi1_name),
            about: text(g.lgrpi1_comment),
        })
        .collect();
    v.sort_by_cached_key(|g| g.name.to_lowercase());
    v
}

/// The administrators' group's name here.
pub fn administrators() -> Option<String> {
    crate::security::by_sid(ADMINISTRATORS).map(|a| a.name)
}

/// Windows signs somebody in by itself when the PC starts. Only read.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-server/user-profiles-and-logon/turn-on-automatic-logon>
pub fn signs_in_by_itself() -> Option<String> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let value = |name| crate::sysinfo::reg_string(HKEY_LOCAL_MACHINE, KEY, name);
    (value("AutoAdminLogon")? == "1")
        .then(|| value("DefaultUserName"))
        .flatten()
}

// --- Changes, which need an administrator ----------------------------------------------------

/// One account, as [`list`] has it, if `change` may be done to it. `asker` is who asks.
fn find(name: &str, asker: &str, change: Option<Change>) -> Result<Person, String> {
    let mut all = list();
    for p in &mut all {
        // The one that asked may not be the administrator who confirmed it.
        p.me = p.name.eq_ignore_ascii_case(asker);
    }
    let who = all.iter().find(|p| p.name.eq_ignore_ascii_case(name));
    let who = who.ok_or("There is no such account any more")?.clone();
    if let Some(c) = change {
        may(&all, &who, c)?;
    }
    Ok(who)
}

/// Sets what one level of the Net functions sets.
///
/// # Safety
/// `data` is the structure of that level, with pointers that are valid.
unsafe fn set<T>(name: &str, level: u32, data: &T) -> Result<(), String> {
    let w = crate::wide(name);
    // SAFETY: as promised; the name is NUL-terminated.
    said(unsafe {
        NetUserSetInfo(
            PCWSTR::null(),
            PCWSTR(w.as_ptr()),
            level,
            (data as *const T).cast(),
            None,
        )
    })
}

/// Adds an account with a password of its own (which doesn't run out), or none.
pub fn add(name: &str, password: &str, admin: bool) -> Result<(), String> {
    good_name(name)?;
    let name = name.trim();
    let (mut w, mut pw) = (crate::wide(name), crate::wide(password));
    let info = USER_INFO_1 {
        usri1_name: PWSTR(w.as_mut_ptr()),
        usri1_password: PWSTR(pw.as_mut_ptr()),
        usri1_priv: USER_PRIV_USER,
        usri1_flags: UF_SCRIPT | USER_ACCOUNT_FLAGS(UF_NORMAL_ACCOUNT) | UF_DONT_EXPIRE_PASSWD,
        ..Default::default()
    };
    // SAFETY: level 1 takes a USER_INFO_1; it and its strings outlive the call.
    let r = unsafe { NetUserAdd(PCWSTR::null(), 1, (&raw const info).cast(), None) };
    wipe(&mut pw);
    said(r)?;
    let who = find(name, "", None)?;
    member(&who, USERS, true)?;
    if admin {
        member(&who, ADMINISTRATORS, true)?;
    }
    Ok(())
}

/// Puts an account in a group (named by its SID) or takes it out; so it may be already.
fn member(who: &Person, group: &str, yes: bool) -> Result<(), String> {
    let group = crate::security::by_sid(group).ok_or("Windows doesn't know the group")?;
    in_group(who, &group.name, yes)
}

fn in_group(who: &Person, group: &str, yes: bool) -> Result<(), String> {
    let group = crate::wide(group);
    let sid = Sid::of(&who.sid)?;
    let entry = LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid: sid.0 };
    let at = (&raw const entry).cast();
    // SAFETY: a NUL-terminated name, and one entry of level 0 whose SID outlives the call.
    let r = unsafe {
        match yes {
            true => NetLocalGroupAddMembers(PCWSTR::null(), PCWSTR(group.as_ptr()), 0, at, 1),
            false => NetLocalGroupDelMembers(PCWSTR::null(), PCWSTR(group.as_ptr()), 0, at, 1),
        }
    };
    match r {
        1377 | 1378 => Ok(()), // it is not, or is, a member already
        r => said(r),
    }
}

struct Sid(PSID);

impl Sid {
    fn of(text: &str) -> Result<Self, String> {
        let w = crate::wide(text);
        let mut sid = PSID::default();
        // SAFETY: NUL-terminated; the out-pointer is a local; the SID is ours.
        unsafe { ConvertStringSidToSidW(PCWSTR(w.as_ptr()), &mut sid) }.map_err(|e| e.message())?;
        Ok(Self(sid))
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        // SAFETY: allocated for us by ConvertStringSidToSidW, freed once.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

pub fn set_admin(name: &str, asker: &str, admin: bool) -> Result<(), String> {
    let who = find(name, asker, (!admin).then_some(Change::MakeStandard))?;
    // Whoever is in neither group could not sign in.
    member(&who, if admin { ADMINISTRATORS } else { USERS }, true)?;
    if !admin {
        member(&who, ADMINISTRATORS, false)?;
    }
    Ok(())
}

pub fn set_group(name: &str, asker: &str, group: &str, yes: bool) -> Result<(), String> {
    if administrators().is_some_and(|a| a.eq_ignore_ascii_case(group)) {
        return set_admin(name, asker, yes);
    }
    in_group(&find(name, asker, None)?, group, yes)
}

/// Changes the name it signs in with. Its folder keeps the old one.
pub fn rename(name: &str, asker: &str, to: &str) -> Result<(), String> {
    good_name(to)?;
    let who = find(name, asker, Some(Change::Rename))?;
    let mut to = crate::wide(to.trim());
    let info = USER_INFO_0 {
        usri0_name: PWSTR(to.as_mut_ptr()),
    };
    // SAFETY: level 0 takes a USER_INFO_0; its string outlives the call.
    unsafe { set(&who.name, 0, &info) }
}

/// Changes the name shown.
pub fn set_full_name(name: &str, full: &str) -> Result<(), String> {
    let who = find(name, "", None)?;
    let mut full = crate::wide(full.trim());
    let info = USER_INFO_1011 {
        usri1011_full_name: PWSTR(full.as_mut_ptr()),
    };
    // SAFETY: level 1011 takes a USER_INFO_1011; its string outlives the call.
    unsafe { set(&who.name, 1011, &info) }
}

/// Gives it another password without the old one. What only the old one opens (saved
/// passwords, encrypted files) is lost to it.
pub fn set_password(name: &str, asker: &str, password: &str) -> Result<(), String> {
    let who = find(name, asker, Some(Change::Password))?;
    let mut pw = crate::wide(password);
    let info = USER_INFO_1003 {
        usri1003_password: PWSTR(pw.as_mut_ptr()),
    };
    // SAFETY: level 1003 takes a USER_INFO_1003; its string outlives the call.
    let r = unsafe { set(&who.name, 1003, &info) };
    wipe(&mut pw);
    r
}

/// Whether it may sign in. One that typed too many wrong passwords may again.
pub fn set_enabled(name: &str, asker: &str, yes: bool) -> Result<(), String> {
    let who = find(name, asker, (!yes).then_some(Change::Disable))?;
    let buf = info(&who.name, 1)?;
    // SAFETY: level 1 is one USER_INFO_1, alive as long as `buf`.
    let mut flags = unsafe { (*buf.0.cast::<USER_INFO_1>()).usri1_flags };
    flags.0 &= !(UF_ACCOUNTDISABLE.0 | UF_LOCKOUT.0);
    if !yes {
        flags.0 |= UF_ACCOUNTDISABLE.0;
    }
    let info = USER_INFO_1008 {
        usri1008_flags: flags,
    };
    // SAFETY: level 1008 takes a USER_INFO_1008.
    unsafe { set(&who.name, 1008, &info) }
}

/// Whether it must choose a new password when it signs in next.
pub fn must_change(name: &str, yes: bool) -> Result<(), String> {
    let who = find(name, "", yes.then_some(Change::Password))?;
    if yes {
        // One whose password never runs out would not be asked.
        let buf = info(&who.name, 1)?;
        // SAFETY: level 1 is one USER_INFO_1, alive as long as `buf`.
        let mut flags = unsafe { (*buf.0.cast::<USER_INFO_1>()).usri1_flags };
        flags.0 &= !UF_DONT_EXPIRE_PASSWD.0;
        let info = USER_INFO_1008 {
            usri1008_flags: flags,
        };
        // SAFETY: level 1008 takes a USER_INFO_1008.
        unsafe { set(&who.name, 1008, &info)? };
    }
    let buf = info(&who.name, 4)?;
    // SAFETY: level 4 is one USER_INFO_4, given back as it came but for one number, while the
    // buffer its pointers go into is alive. Its password is null, which leaves it as it is.
    unsafe {
        let i = buf.0.cast::<USER_INFO_4>();
        (*i).usri4_password = PWSTR::null();
        (*i).usri4_password_expired = u32::from(yes);
        set(&who.name, 4, &*i)
    }
}

/// Removes an account; its files too, if told so.
pub fn remove(name: &str, asker: &str, files: bool) -> Result<(), String> {
    let who = find(name, asker, Some(Change::Remove))?;
    let w = crate::wide(&who.name);
    // SAFETY: a NUL-terminated name.
    said(unsafe { NetUserDel(PCWSTR::null(), PCWSTR(w.as_ptr())) })?;
    if files && !who.sid.is_empty() {
        let sid = crate::wide(&who.sid);
        // SAFETY: a NUL-terminated SID; no other folder or PC.
        unsafe { DeleteProfileW(PCWSTR(sid.as_ptr()), PCWSTR::null(), PCWSTR::null()) }.map_err(
            |e| {
                format!(
                    "The account was removed, but its files were not: {}",
                    e.message()
                )
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, admin: bool, me: bool) -> Person {
        Person {
            name: name.into(),
            admin,
            me,
            ..Default::default()
        }
    }

    #[test]
    fn nobody_is_locked_out() {
        use Change::*;
        let (anna, ben) = (person("Anna", true, true), person("Ben", false, false));
        let all = [anna.clone(), ben.clone()];
        for c in [MakeStandard, Disable, Remove] {
            assert!(may(&all, &anna, c).is_err(), "{c:?}");
            assert!(may(&all, &ben, c).is_ok(), "{c:?}");
        }
        assert!(may(&all, &anna, Rename).is_ok() && may(&all, &anna, Password).is_ok());
        // The only administrator, when asked by somebody who is none.
        let all = [person("Anna", true, false), person("Ben", false, true)];
        assert!(may(&all, &all[0], Remove).is_err());
        // One that may not sign in is no help.
        let mut carl = person("Carl", true, false);
        carl.disabled = true;
        let all = [person("Anna", true, false), carl.clone()];
        assert!(may(&all, &all[0], Disable).is_err());
        assert!(may(&all, &carl, Remove).is_ok());
        carl.disabled = false;
        let all = [person("Anna", true, false), carl];
        assert!(may(&all, &all[0], Disable).is_ok());
    }

    #[test]
    fn windows_own_and_online_accounts() {
        let mut p = person("Guest", false, false);
        p.built_in = true;
        assert!(may(&[], &p, Change::Remove).is_err());
        assert!(may(&[], &p, Change::Disable).is_ok());
        let mut p = person("Ben", false, false);
        p.online = Some(("ben@example.com".into(), "MicrosoftAccount".into()));
        assert!(may(&[], &p, Change::Password).is_err());
        assert!(built_in("S-1-5-21-1-2-3-501") && !built_in("S-1-5-21-1-2-3-1001"));
        assert!(!built_in(""));
    }

    #[test]
    fn names_windows_takes() {
        assert!(good_name("Zo\u{EB} B").is_ok());
        for bad in [
            "",
            "  ",
            "...",
            "a\\b",
            "a@b",
            "a.",
            "abcdefghijklmnopqrstu",
        ] {
            assert!(good_name(bad).is_err(), "{bad}");
        }
    }

    /// Counts only: names are not printed.
    #[test]
    #[ignore = "reads this machine's accounts"]
    fn lists_people() {
        let v = list();
        let on = v.iter().filter(|p| !p.disabled).count();
        println!(
            "{} accounts, {on} in use, {} groups",
            v.len(),
            groups().len()
        );
        assert_eq!(v.iter().filter(|p| p.me).count(), 1);
        assert!(v.iter().any(|p| p.admin && !p.disabled));
        assert!(administrators().is_some());
    }
}
