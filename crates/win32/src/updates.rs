//! Windows Update, read only: the updates waiting to be installed and the update history,
//! through the Windows Update Agent API (`IUpdateSession`). Installing needs administrator
//! rights and Windows Update's own UI; CrowShell only shows the state and opens that.
//!
//! A search asks Windows Update (and may contact Microsoft's servers, as Windows itself does)
//! and can take a minute; call these on a worker thread with a COM apartment.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nn-wuapi-iupdatesession>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdatesearcher-search>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdatesearcher-queryhistory>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-varianttimetosystemtime>

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::System::UpdateAgent::{
    IUpdateSearcher, IUpdateSession, UpdateSession, orcAborted, orcFailed, orcSucceeded,
};
use windows::Win32::System::Variant::VariantTimeToSystemTime;
use windows::core::BSTR;

/// An update waiting to be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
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

fn searcher() -> crate::Result<IUpdateSearcher> {
    // SAFETY: COM is initialized on this thread (documented requirement); interfaces are
    // released on drop.
    unsafe {
        let session: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)?;
        let _ = session.SetClientApplicationID(&BSTR::from("CrowShell Settings"));
        session.CreateUpdateSearcher()
    }
}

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
        let result = s.Search(&BSTR::from(
            "IsInstalled=0 and IsHidden=0 and Type='Software'",
        ))?;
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
                title: text(&u.Title()?),
                kb,
                size: size.filter(|&s| s > 0),
                downloaded: u.IsDownloaded().is_ok_and(|b| b.as_bool()),
            });
        }
    }
    Ok(out)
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
