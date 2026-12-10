//! Packaged ("Store") apps of this user: listing them and removing one. Blocks: worker threads
//! in a multithreaded apartment only.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.findpackagesforuser>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.removepackageasync>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package>

use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::PackageManager;
use windows::core::HSTRING;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// For [`remove`].
    pub full_name: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// `YYYYMMDD`.
    pub installed: Option<String>,
    /// A picture.
    pub logo: Option<String>,
    pub location: Option<String>,
}

/// The apps the user can remove, by name: not the parts of Windows, nor what apps share.
pub fn list() -> crate::Result<Vec<App>> {
    // No user is this one.
    let all = PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?;
    let mut v: Vec<App> = all.into_iter().filter_map(|p| read(&p)).collect();
    v.sort_by_cached_key(|a| a.name.to_lowercase());
    v.dedup_by(|a, b| a.full_name == b.full_name);
    Ok(v)
}

/// A Store app's family name, what it is called and its picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub family: String,
    pub name: String,
    pub logo: Option<String>,
}

/// What every Store app of this user is called, Windows' own too.
pub fn names() -> crate::Result<Vec<Named>> {
    let all = PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?;
    let name = |p: Package| -> Option<Named> {
        if p.IsFramework().unwrap_or(false) || p.IsResourcePackage().unwrap_or(false) {
            return None;
        }
        let id = p.Id().ok()?;
        let text = |s: crate::Result<HSTRING>| s.map(|s| s.to_string_lossy()).unwrap_or_default();
        let mut name = text(p.DisplayName());
        if name.is_empty() || name.starts_with("ms-resource:") {
            name = text(id.Name());
        }
        Some(Named {
            family: text(id.FamilyName()),
            name,
            logo: logo(&p),
        })
    };
    Ok(all.into_iter().filter_map(name).collect())
}

fn logo(p: &Package) -> Option<String> {
    let uri = p.Logo().and_then(|u| u.AbsoluteUri()).ok()?;
    file_of(&uri.to_string_lossy())
}

fn read(p: &Package) -> Option<App> {
    let yes = |b: crate::Result<bool>| b.unwrap_or(false);
    if yes(p.IsFramework())
        || yes(p.IsResourcePackage())
        || yes(p.IsOptional())
        || p.SignatureKind().ok()? == PackageSignatureKind::System
    {
        return None;
    }
    let id = p.Id().ok()?;
    let v = id.Version().ok()?;
    let text = |s: crate::Result<HSTRING>| s.map(|s| s.to_string_lossy()).unwrap_or_default();
    let mut name = text(p.DisplayName());
    if name.is_empty() || name.starts_with("ms-resource:") {
        name = text(id.Name());
    }
    let logo = logo(p);
    Some(App {
        full_name: text(id.FullName()),
        name,
        publisher: text(p.PublisherDisplayName()),
        version: format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision),
        installed: p
            .InstalledDate()
            .ok()
            .and_then(|d| crate::clock::from_file_time(d.universal_time.max(0) as u64))
            .filter(|t| t.year() > 2000)
            .map(|t| format!("{:04}{:02}{:02}", t.year(), t.month(), t.day())),
        location: p.InstalledPath().ok().map(|s| s.to_string_lossy()),
        logo,
    })
}

/// The file a "file:///C:/a%20b.png" names.
fn file_of(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file:///")?;
    let mut out = Vec::new();
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                let hex = std::str::from_utf8(&hex).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
            }
            b'/' => out.push(b'\\'),
            b => out.push(b),
        }
    }
    String::from_utf8(out).ok()
}

/// Removes an app for this user.
pub fn remove(full_name: &str) -> Result<(), String> {
    let r = PackageManager::new()
        .and_then(|m| m.RemovePackageAsync(&HSTRING::from(full_name)))
        .and_then(|op| op.join())
        .map_err(|e| e.message())?;
    match r.ExtendedErrorCode() {
        Ok(e) if e.is_err() => Err(r
            .ErrorText()
            .map(|t| t.to_string_lossy())
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| e.message())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_uris() {
        assert_eq!(
            file_of("file:///C:/Program%20Files/WindowsApps/a.png").as_deref(),
            Some(r"C:\Program Files\WindowsApps\a.png")
        );
        assert_eq!(file_of("ms-appx:///a.png"), None);
    }
}
