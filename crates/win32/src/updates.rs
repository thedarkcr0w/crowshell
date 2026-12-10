//! Windows Update through the Windows Update Agent API (`IUpdateSession`): the updates waiting,
//! the update history, installing updates (which needs administrator rights), and how
//! Windows Update is set up.
//!
//! A search asks Windows Update (and may contact Microsoft's servers, as Windows itself does)
//! and can take a minute; call these on a worker thread with a COM apartment.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nn-wuapi-iupdatesession>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdatesearcher-search>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdatesearcher-queryhistory>
//! - <https://learn.microsoft.com/en-us/windows/win32/wua_sdk/searching--downloading--and-installing-updates>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nn-wuapi-iupdateinstaller2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-varianttimetosystemtime>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nn-wuapi-iautomaticupdatesresults>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nn-wuapi-isysteminformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdateservicemanager2-addservice2>
//! - <https://learn.microsoft.com/en-us/windows/win32/wua_sdk/opt-in-to-microsoft-update>
//! - <https://learn.microsoft.com/en-us/windows/deployment/update/waas-wu-settings> (policies)

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME, VARIANT_TRUE};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::System::UpdateAgent::{
    AutomaticUpdates, IAutomaticUpdates2, ISystemInformation, IUpdate, IUpdate3, IUpdateCollection,
    IUpdateInstaller2, IUpdateSearcher, IUpdateServiceManager2, IUpdateSession, SystemInformation,
    UpdateCollection, UpdateServiceManager, UpdateSession, asfAllowOnlineRegistration,
    asfAllowPendingRegistration, asfRegisterServiceWithAU, orcAborted, orcFailed, orcSucceeded,
    orcSucceededWithErrors, utDriver,
};
use windows::Win32::System::Variant::{VARIANT, VT_DATE, VariantTimeToSystemTime};
use windows::core::{BSTR, Interface};

/// An update waiting to be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// For [`install`].
    pub id: String,
    pub title: String,
    /// "KB5040442".
    pub kb: Option<String>,
    /// Largest download, bytes.
    pub size: Option<u64>,
    pub downloaded: bool,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Windows installs it by itself, sooner or later.
    Usual,
    /// Only when the user wants it.
    Optional,
    Driver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed,
    Cancelled,
    /// In progress, or succeeded with errors.
    Other,
}

/// An entry of the update history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    pub title: String,
    /// FILETIME (UTC).
    pub date: Option<u64>,
    pub outcome: Outcome,
}

fn session() -> crate::Result<IUpdateSession> {
    // SAFETY: COM is initialized on this thread (documented requirement); interfaces are
    // released on drop.
    unsafe {
        let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)?;
        let _ = session.SetClientApplicationID(&BSTR::from("CrowShell Settings"));
        Ok(session)
    }
}

fn searcher() -> crate::Result<IUpdateSearcher> {
    // SAFETY: as in `session`.
    unsafe { session()?.CreateUpdateSearcher() }
}

/// What is looked for: updates and drivers that apply to this PC and are not installed or
/// hidden.
const WAITING: &str = "IsInstalled=0 and IsHidden=0";

fn text(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

/// An OLE automation date as a FILETIME.
fn ole_date(d: f64) -> Option<u64> {
    let mut st = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    // SAFETY: plain conversions into locals.
    unsafe {
        if VariantTimeToSystemTime(d, &mut st) == 0 {
            return None;
        }
        SystemTimeToFileTime(&st, &mut ft).ok()?;
    }
    Some(((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64)
}

/// Updates and drivers that apply to this PC and are not installed or hidden.
pub fn pending() -> crate::Result<Vec<Pending>> {
    let s = searcher()?;
    let mut out = Vec::new();
    // SAFETY: as in `searcher`; collection indexes stay below their counts.
    unsafe {
        let result = s.Search(&BSTR::from(WAITING))?;
        let updates = result.Updates()?;
        for i in 0..updates.Count()? {
            let u = updates.get_Item(i)?;
            let kbs = u.KBArticleIDs().ok();
            let kb = kbs
                .and_then(|k| (k.Count().ok()? > 0).then(|| k.get_Item(0).ok()).flatten())
                .map(|b| format!("KB{}", text(&b)));
            let size = u
                .MaxDownloadSize()
                .ok()
                .and_then(|d| windows::Win32::System::Ole::VarUI8FromDec(&d).ok());
            out.push(Pending {
                id: text(&u.Identity()?.UpdateID()?),
                title: text(&u.Title()?),
                kb,
                size: size.filter(|&s| s > 0),
                downloaded: u.IsDownloaded().is_ok_and(|b| b.as_bool()),
                kind: if u.Type().is_ok_and(|t| t == utDriver) {
                    Kind::Driver
                } else if u
                    .cast::<IUpdate3>()
                    .and_then(|u| u.BrowseOnly())
                    .is_ok_and(|b| b.as_bool())
                {
                    Kind::Optional
                } else {
                    Kind::Usual
                },
            });
        }
    }
    Ok(out)
}

/// How far [`install`] is: which of how many, and its title.
pub enum Step<'a> {
    Searching,
    Downloading(usize, usize, &'a str),
    Installing(usize, usize, &'a str),
}

/// How [`install`] ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub installed: u32,
    pub failed: u32,
    /// Windows has to restart to finish.
    pub restart: bool,
}

/// Downloads and installs the waiting updates with these ids, one after the other, accepting
/// their terms. Takes as long as it takes; needs an administrator.
pub fn install(ids: &[&str], mut step: impl FnMut(Step<'_>)) -> crate::Result<Done> {
    step(Step::Searching);
    let session = session()?;
    let mut updates: Vec<IUpdate> = Vec::new();
    // SAFETY: as in `session`; collection indexes stay below their counts.
    unsafe {
        let found = session
            .CreateUpdateSearcher()?
            .Search(&BSTR::from(WAITING))?
            .Updates()?;
        for i in 0..found.Count()? {
            let u = found.get_Item(i)?;
            let id = text(&u.Identity()?.UpdateID()?);
            if ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                updates.push(u);
            }
        }
    }
    let mut done = Done::default();
    let n = updates.len();
    for (i, u) in updates.iter().enumerate() {
        // SAFETY: as in `session`.
        let title = unsafe { u.Title() }.map(|t| text(&t)).unwrap_or_default();
        let one = install_one(&session, u, |downloaded| {
            step(match downloaded {
                false => Step::Downloading(i + 1, n, &title),
                true => Step::Installing(i + 1, n, &title),
            });
        });
        match one {
            Ok(restart) => {
                done.installed += 1;
                done.restart |= restart;
            }
            Err(_) => done.failed += 1,
        }
    }
    Ok(done)
}

/// Installs one update; whether Windows has to restart for it. `step` is told when the
/// download starts (`false`) and when it is there (`true`).
fn install_one(
    session: &IUpdateSession,
    u: &IUpdate,
    mut step: impl FnMut(bool),
) -> crate::Result<bool> {
    let worked = |code| match code {
        c if c == orcSucceeded || c == orcSucceededWithErrors => Ok(()),
        _ => Err(crate::Error::from(windows::Win32::Foundation::E_FAIL)),
    };
    // SAFETY: as in `session`.
    unsafe {
        // One that asks the user something would wait forever.
        if u.InstallationBehavior()
            .and_then(|b| b.CanRequestUserInput())
            .is_ok_and(|b| b.as_bool())
        {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        if !u.EulaAccepted()?.as_bool() {
            u.AcceptEula()?;
        }
        let list: IUpdateCollection =
            CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER)?;
        list.Add(u)?;
        step(false);
        if !u.IsDownloaded()?.as_bool() {
            let d = session.CreateUpdateDownloader()?;
            d.SetUpdates(&list)?;
            worked(d.Download()?.ResultCode()?)?;
        }
        step(true);
        let installer = session.CreateUpdateInstaller()?;
        if let Ok(i) = installer.cast::<IUpdateInstaller2>() {
            let _ = i.SetForceQuiet(VARIANT_TRUE);
        }
        installer.SetUpdates(&list)?;
        let r = installer.Install()?;
        worked(r.ResultCode()?)?;
        Ok(r.RebootRequired()?.as_bool())
    }
}

/// The newest `max` history entries (installs and their results), newest first.
pub fn history(max: i32) -> crate::Result<Vec<Past>> {
    let s = searcher()?;
    let mut out = Vec::new();
    // SAFETY: as in `pending`.
    unsafe {
        let total = s.GetTotalHistoryCount()?;
        if total <= 0 {
            return Ok(out);
        }
        let entries = s.QueryHistory(0, total.min(max))?;
        for i in 0..entries.Count()? {
            let e = entries.get_Item(i)?;
            let title = e.Title().map(|t| text(&t)).unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let outcome = match e.ResultCode() {
                Ok(c) if c == orcSucceeded => Outcome::Succeeded,
                Ok(c) if c == orcFailed => Outcome::Failed,
                Ok(c) if c == orcAborted => Outcome::Cancelled,
                _ => Outcome::Other,
            };
            out.push(Past {
                title,
                date: e.Date().ok().and_then(ole_date),
                outcome,
            });
        }
    }
    Ok(out)
}

// --- How it is set up -----------------------------------------------------------------------

/// Windows Update as it is now.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// FILETIMEs (UTC).
    pub checked: Option<u64>,
    pub installed: Option<u64>,
    /// Windows has to restart for what was installed.
    pub restart: bool,
    /// Updates of Microsoft's other products come too; `None` when it can't be told.
    pub others: Option<bool>,
    /// Services it needs that are turned off.
    pub disabled: Vec<&'static str>,
    /// What an administrator's policies say about it, in words.
    pub policies: Vec<String>,
    /// Until when Windows' own page has put updates off ("2026-01-02T03:04:05Z").
    pub paused: Option<String>,
    /// From which hour to which Windows does not restart by itself.
    pub active: Option<(u32, u32)>,
}

/// "Microsoft Update", which brings updates of Microsoft's other products.
const MICROSOFT_UPDATE: &str = "7971f918-a847-4430-9279-4c52d1efe18d";
const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
/// Where Windows' own page keeps what is chosen there. Only read.
const PAGE: &str = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";

pub fn status() -> Status {
    use crate::services::{self, StartType};
    use crate::sysinfo::{reg_dword, reg_string};
    let mut s = Status::default();
    // SAFETY: as in `session`.
    unsafe {
        let auto: crate::Result<IAutomaticUpdates2> =
            CoCreateInstance(&AutomaticUpdates, None, CLSCTX_INPROC_SERVER);
        if let Ok(r) = auto.and_then(|a| a.Results()) {
            s.checked = r.LastSearchSuccessDate().ok().and_then(|v| date(&v));
            s.installed = r.LastInstallationSuccessDate().ok().and_then(|v| date(&v));
        }
        let info: crate::Result<ISystemInformation> =
            CoCreateInstance(&SystemInformation, None, CLSCTX_INPROC_SERVER);
        s.restart = info
            .and_then(|i| i.RebootRequired())
            .is_ok_and(|b| b.as_bool());
    }
    s.others = others().ok();
    for (name, words) in [
        ("wuauserv", "Windows Update"),
        ("UsoSvc", "Update Orchestrator"),
        ("BITS", "Background Intelligent Transfer"),
    ] {
        let start = services::config(name).ok().and_then(|c| c.start);
        if start == Some(StartType::Disabled) {
            s.disabled.push(words);
        }
    }
    let policy = |sub: &str, n: &str| reg_dword(HKEY_LOCAL_MACHINE, sub, n);
    let au = format!(r"{POLICY}\AU");
    s.policies = policy_words(
        policy(&au, "NoAutoUpdate"),
        policy(&au, "AUOptions"),
        policy(&au, "UseWUServer")
            .filter(|n| *n == 1)
            .and_then(|_| reg_string(HKEY_LOCAL_MACHINE, POLICY, "WUServer")),
        policy(POLICY, "DisableWindowsUpdateAccess") == Some(1)
            || policy(POLICY, "SetDisableUXWUAccess") == Some(1),
        policy(POLICY, "DeferQualityUpdates") == Some(1)
            || policy(POLICY, "DeferFeatureUpdates") == Some(1),
        policy(POLICY, "ExcludeWUDriversInQualityUpdate") == Some(1),
    );
    s.paused =
        reg_string(HKEY_LOCAL_MACHINE, PAGE, "PauseUpdatesExpiryTime").filter(|t| !t.is_empty());
    let hour = |n| reg_dword(HKEY_LOCAL_MACHINE, PAGE, n).filter(|h| *h < 24);
    s.active = hour("ActiveHoursStart").zip(hour("ActiveHoursEnd"));
    s
}

/// What policies come to, in words. (Pure; unit tested.)
fn policy_words(
    no_auto: Option<u32>,
    options: Option<u32>,
    server: Option<String>,
    no_access: bool,
    deferred: bool,
    no_drivers: bool,
) -> Vec<String> {
    let mut v = Vec::new();
    if no_access {
        v.push("Windows Update is turned off.".to_string());
    }
    if no_auto == Some(1) {
        v.push("Windows doesn't look for updates by itself.".into());
    } else {
        match options {
            Some(2) => v.push("Windows asks before it downloads updates.".into()),
            Some(3) => v.push("Windows asks before it installs updates.".into()),
            _ => {}
        }
    }
    if let Some(s) = server {
        v.push(format!("Updates come from {s}."));
    }
    if deferred {
        v.push("New updates come later than elsewhere.".into());
    }
    if no_drivers {
        v.push("Drivers don't come with updates.".into());
    }
    v
}

/// A date in a VARIANT.
fn date(v: &VARIANT) -> Option<u64> {
    // SAFETY: the member read is the one the type names.
    unsafe {
        let a = &v.Anonymous.Anonymous;
        match a.vt {
            VT_DATE => ole_date(a.Anonymous.date),
            _ => None,
        }
    }
}

fn manager() -> crate::Result<IUpdateServiceManager2> {
    // SAFETY: as in `session`.
    unsafe { CoCreateInstance(&UpdateServiceManager, None, CLSCTX_INPROC_SERVER) }
}

/// Updates of Microsoft's other products (Office, SQL Server) come too.
fn others() -> crate::Result<bool> {
    // SAFETY: as in `pending`.
    unsafe {
        let all = manager()?.Services()?;
        for i in 0..all.Count()? {
            let s = all.get_Item(i)?;
            if text(&s.ServiceID()?).eq_ignore_ascii_case(MICROSOFT_UPDATE) {
                return Ok(s.IsRegisteredWithAU().is_ok_and(|b| b.as_bool()));
            }
        }
    }
    Ok(false)
}

/// Adds or removes Microsoft's other products. Administrators only.
pub fn set_others(on: bool) -> crate::Result<()> {
    let id = BSTR::from(MICROSOFT_UPDATE);
    let m = manager()?;
    // SAFETY: as in `session`; no file of permissions, as documented.
    unsafe {
        if on {
            let flags = asfAllowPendingRegistration.0
                | asfAllowOnlineRegistration.0
                | asfRegisterServiceWithAU.0;
            m.AddService2(&id, flags, &BSTR::new())?;
            Ok(())
        } else {
            m.UnregisterServiceWithAU(&id)
        }
    }
}

/// An update of Windows' that is installed.
/// <https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-quickfixengineering>
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// "KB5040442".
    pub kb: String,
    /// "Security Update".
    pub kind: String,
    /// As Windows writes it.
    pub date: String,
}

/// Windows' updates that are installed, and may be taken off again.
pub fn installed() -> crate::Result<Vec<Installed>> {
    let rows = crate::hw::wmi::Wmi::connect(r"root\cimv2")?.query(
        "SELECT HotFixID, Description, InstalledOn FROM Win32_QuickFixEngineering",
        &["HotFixID", "Description", "InstalledOn"],
    )?;
    let one = |r: Vec<crate::hw::wmi::Value>| {
        let text = |i: usize| r[i].text().unwrap_or_default().to_string();
        let kb = text(0);
        kb.starts_with("KB").then(|| Installed {
            kb,
            kind: text(1),
            date: text(2),
        })
    };
    Ok(rows.into_iter().filter_map(one).collect())
}

/// Takes an update off again, in Windows' own window, which asks first and says when the PC
/// has to restart. Needs an administrator.
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-server/deployment/windows-update-standalone-installer>
pub fn uninstall(kb: &str) -> crate::Result<()> {
    let number = kb.strip_prefix("KB").unwrap_or(kb);
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let wusa = crate::elevated::system32("wusa.exe");
    crate::shell::run_as(&wusa, &format!("/uninstall /kb:{number} /norestart"))
}

#[cfg(test)]
mod tests {
    use super::policy_words;

    #[test]
    fn policies_in_words() {
        assert!(policy_words(None, Some(4), None, false, false, false).is_empty());
        let v = policy_words(
            Some(1),
            Some(2),
            Some("http://wsus".into()),
            false,
            true,
            false,
        );
        assert_eq!(v.len(), 3);
        assert!(v[1].contains("http://wsus"));
    }

    #[test]
    fn only_updates_are_taken_off() {
        assert!(super::uninstall("KB1 /quiet").is_err());
        assert!(super::uninstall("KB").is_err());
    }

    /// Reads only.
    #[test]
    #[ignore]
    fn reads_status() {
        let _com = crate::com::init_mta().unwrap();
        println!("{:#?}", super::status());
        println!("{:#?}", super::installed());
    }

    /// Reads the update history (machine dependent; reads only, shows nothing).
    #[test]
    #[ignore]
    fn reads_history() {
        let _com = crate::com::init_sta().unwrap();
        for p in super::history(8).unwrap() {
            println!("{:?} {:?} {}", p.outcome, p.date, p.title);
        }
    }
}
