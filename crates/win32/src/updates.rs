//! Windows Update through the Windows Update Agent API (`IUpdateSession`): the updates waiting,
//! the update history, and installing updates (which needs administrator rights).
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

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME, VARIANT_TRUE};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::System::UpdateAgent::{
    IUpdate, IUpdateCollection, IUpdateInstaller2, IUpdateSearcher, IUpdateSession,
    UpdateCollection, UpdateSession, orcAborted, orcFailed, orcSucceeded, orcSucceededWithErrors,
};
use windows::Win32::System::Variant::VariantTimeToSystemTime;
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

/// What is looked for: software updates that apply to this PC and are not installed or
/// hidden.
const WAITING: &str = "IsInstalled=0 and IsHidden=0 and Type='Software'";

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

/// Software updates that apply to this PC and are not installed or hidden.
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

#[cfg(test)]
mod tests {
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
