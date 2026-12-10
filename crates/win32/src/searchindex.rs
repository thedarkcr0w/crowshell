//! What Windows Search indexes: the folders it looks into and the ones it leaves out, and
//! building the index anew (Control Panel's "Indexing Options"). Blocking, with COM: worker
//! threads only. Everything fails while the Windows Search service is off.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/searchapi/nn-searchapi-isearchcrawlscopemanager>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/searchapi/nn-searchapi-isearchcatalogmanager>

use std::path::Path;

use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Search::{
    CATALOG_STATUS_IDLE, CATALOG_STATUS_PAUSED, CSearchManager, CatalogStatus, FF_INDEXCOMPLEXURLS,
    ISearchCatalogManager, ISearchManager,
};
use windows::core::{PCWSTR, PWSTR, w};

/// A folder that is looked into, or left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// As Windows Search writes it ("file:///C:\Users\*").
    pub url: String,
    pub folder: String,
    pub included: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// All is indexed.
    Nothing,
    /// It waits, until the PC is not used, or is plugged in.
    Waiting,
    Indexing,
}

#[derive(Clone, Debug)]
pub struct Index {
    pub places: Vec<Place>,
    /// Files that are in it.
    pub items: i32,
    /// Files that still have to be looked at.
    pub left: i32,
    pub doing: Doing,
}

fn catalog() -> crate::Result<ISearchCatalogManager> {
    // SAFETY: COM is initialized on this thread (documented); a literal string.
    unsafe {
        let m: ISearchManager = CoCreateInstance(&CSearchManager, None, CLSCTX_LOCAL_SERVER)?;
        m.GetCatalog(w!("SystemIndex"))
    }
}

/// Takes ownership of a COM-allocated string.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string allocated with CoTaskMemAlloc, read and freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}

/// The folder of a rule for files; `None` for mail and the like, and for rules about names.
/// (Pure; unit tested.)
fn folder(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file:///")?;
    // "file:///C:\[6d02...]\Users\" has the volume's id after the drive.
    let rest = match rest.find('[') {
        Some(i) => format!("{}{}", &rest[..i], rest[i..].split_once(']')?.1),
        None => rest.to_string(),
    };
    let rest = rest.replace('/', "\\").replace("\\\\", "\\");
    let path = rest.trim_end_matches('*').trim_end_matches('\\');
    if path.contains('*') || path.len() < 2 || path.as_bytes()[1] != b':' {
        return None;
    }
    Some(match path.len() {
        2 => format!("{path}\\"),
        _ => path.to_string(),
    })
}

fn url(folder: &str) -> String {
    format!("file:///{}\\", folder.trim_end_matches('\\'))
}

/// Asking a service that is off would start it.
fn runs() -> bool {
    crate::services::list().is_ok_and(|all| {
        all.iter().any(|s| {
            s.name.eq_ignore_ascii_case("WSearch") && s.state != crate::services::State::Stopped
        })
    })
}

pub fn read() -> crate::Result<Index> {
    if !runs() {
        return Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "Its service doesn't run",
        ));
    }
    let c = catalog()?;
    let mut places = Vec::new();
    // SAFETY: plain calls; every out-pointer is a local's and every string is freed by `take`.
    unsafe {
        let rules = c.GetCrawlScopeManager()?.EnumerateScopeRules()?;
        loop {
            let mut one = [None];
            let mut n = 0;
            if rules.Next(&mut one, &mut n).is_err() || n == 0 {
                break;
            }
            let Some(rule) = one[0].take() else { break };
            let url = take(rule.PatternOrURL()?);
            if let Some(folder) = folder(&url) {
                places.push(Place {
                    url,
                    folder,
                    included: rule.IsIncluded()?.as_bool(),
                });
            }
        }
        places.sort_by_key(|p| (!p.included, p.folder.to_lowercase()));
        places.dedup_by(|a, b| a.included == b.included && a.folder == b.folder);
        let (mut left, mut queue, mut first) = (0, 0, 0);
        c.NumberOfItemsToIndex(&mut left, &mut queue, &mut first)?;
        let (mut status, mut why) = (CatalogStatus::default(), Default::default());
        c.GetCatalogStatus(&mut status, &mut why)?;
        Ok(Index {
            places,
            items: c.NumberOfItems()?,
            left: left.saturating_add(queue),
            doing: match status {
                CATALOG_STATUS_IDLE => Doing::Nothing,
                CATALOG_STATUS_PAUSED => Doing::Waiting,
                _ => Doing::Indexing,
            },
        })
    }
}

/// Looks into a folder and all in it, or leaves it out.
pub fn include(folder: &Path, yes: bool) -> crate::Result<()> {
    let url = crate::wide(&url(&folder.to_string_lossy()));
    // SAFETY: a NUL-terminated string that outlives the calls.
    unsafe {
        let scope = catalog()?.GetCrawlScopeManager()?;
        scope.AddUserScopeRule(
            PCWSTR(url.as_ptr()),
            yes,
            true,
            FF_INDEXCOMPLEXURLS.0 as u32,
        )?;
        scope.SaveAll()
    }
}

/// Forgets what was said about a folder: it goes by the one it is in again.
pub fn forget(place: &Place) -> crate::Result<()> {
    let url = crate::wide(&place.url);
    // SAFETY: a NUL-terminated string that outlives the calls.
    unsafe {
        let scope = catalog()?.GetCrawlScopeManager()?;
        scope.RemoveScopeRule(PCWSTR(url.as_ptr()))?;
        scope.SaveAll()
    }
}

/// Throws the index away and builds it again, which takes hours.
pub fn rebuild() -> crate::Result<()> {
    // SAFETY: a plain method call.
    unsafe { catalog()?.Reset() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_rules() {
        for (url, is) in [
            (r"file:///C:\Users\", Some(r"C:\Users")),
            (r"file:///C:\Users\*", Some(r"C:\Users")),
            ("file:///D:/", Some(r"D:\")),
            (r"file:///C:\[6d02a-1]\Windows\", Some(r"C:\Windows")),
            (r"file:///*\.git\*", None),
            (r"file:///C:\Users\*\AppData\", None),
            ("mapi16://{S-1-5}/", None),
        ] {
            assert_eq!(folder(url).as_deref(), is, "{url}");
        }
        assert_eq!(url(r"C:\My Files\"), r"file:///C:\My Files\");
    }
}
