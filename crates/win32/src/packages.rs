//! Packaged ("Store") apps of this user: listing them, removing, closing, repairing and
//! resetting one. Blocks: worker threads
//! in a multithreaded apartment only.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.findpackagesforuser>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.removepackageasync>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.deployment.packagemanager.registerpackagebyfullnameasync>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.management.core.applicationdatamanager.createforpackagefamily>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.storage.applicationdata.clearasync>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ipackagedebugsettings-terminateallprocesses>

use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Core::ApplicationDataManager;
use windows::Management::Deployment::{DeploymentOptions, DeploymentResult, PackageManager};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{IPackageDebugSettings, PackageDebugSettings};
use windows::core::HSTRING;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// For [`remove`].
    pub full_name: String,
    /// Its name in any version, for [`reset`] and [`commands`].
    pub family: String,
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
        family: text(id.FamilyName()),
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

/// The family of the app a program is of, by the folder its version is installed in: that of
/// "C:\Program Files\WindowsApps\Name_1.2.3.4_x64__id\app.exe" is "Name_id". (Pure; unit
/// tested.)
fn family_of(program: &str) -> Option<String> {
    program_of(program).map(|(family, _)| family)
}

/// That family, and where in the package's folder the program is. (Pure; unit tested.)
pub(crate) fn program_of(program: &str) -> Option<(String, String)> {
    const DIR: &str = r"\windowsapps\";
    let at = program.to_ascii_lowercase().find(DIR)? + DIR.len();
    let (full, rest) = program[at..].split_once('\\')?;
    match full.split('_').collect::<Vec<_>>()[..] {
        [name, _, _, _, id] if !name.is_empty() && !id.is_empty() => {
            Some((format!("{name}_{id}"), rest.to_string()))
        }
        _ => None,
    }
}

/// What starts the app a program is of, in the version that is installed now: its id in the
/// applications' folder ([`crate::shell::open_app`]).
/// <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package.getapplistentries>
pub fn app_of(program: &str) -> Option<String> {
    let family = HSTRING::from(family_of(program)?);
    let m = PackageManager::new().ok()?;
    let found = m.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &family);
    let app = found.ok()?.into_iter().next()?.GetAppListEntries().ok()?;
    let id = app.into_iter().next()?.AppUserModelId().ok()?;
    Some(id.to_string_lossy())
}

/// Where a program of an app is in the version that is installed now.
/// <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.package.installedpath>
pub fn program_now(program: &str) -> Option<String> {
    const DIR: &str = r"\windowsapps\";
    let family = HSTRING::from(family_of(program)?);
    let at = program.to_ascii_lowercase().find(DIR)? + DIR.len();
    let (_, rest) = program[at..].split_once('\\')?;
    let m = PackageManager::new().ok()?;
    let found = m.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &family);
    let dir = found.ok()?.into_iter().next()?.InstalledPath().ok()?;
    let now = std::path::Path::new(&dir.to_string_lossy()).join(rest);
    now.is_file().then(|| now.to_string_lossy().into_owned())
}

/// Removes an app for this user.
pub fn remove(full_name: &str) -> Result<(), String> {
    let r = PackageManager::new()
        .and_then(|m| m.RemovePackageAsync(&HSTRING::from(full_name)))
        .and_then(|op| op.join())
        .map_err(|e| e.message())?;
    ended(r)
}

/// Ends everything of an app that runs.
pub fn close(full_name: &str) -> crate::Result<()> {
    // SAFETY: COM is initialized on this thread (the module's contract).
    unsafe {
        let s: IPackageDebugSettings =
            CoCreateInstance(&PackageDebugSettings, None, CLSCTX_INPROC_SERVER)?;
        s.TerminateAllProcesses(&HSTRING::from(full_name))
    }
}

/// Sets an app up again from what is installed of it; what it saved stays.
pub fn repair(full_name: &str) -> Result<(), String> {
    let r = PackageManager::new()
        .and_then(|m| {
            m.RegisterPackageByFullNameAsync(
                &HSTRING::from(full_name),
                None,
                DeploymentOptions::ForceApplicationShutdown,
            )
        })
        .and_then(|op| op.join())
        .map_err(|e| e.message())?;
    ended(r)
}

/// Deletes everything an app saved for this user: it starts as if it were new.
pub fn reset(family: &str) -> crate::Result<()> {
    ApplicationDataManager::CreateForPackageFamily(&HSTRING::from(family))?
        .ClearAllAsync()?
        .join()
}

/// The words an app can be started by in a terminal: "wt.exe".
/// <https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-extensions#alias>
pub fn commands(family: &str) -> Vec<String> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let dir = std::path::PathBuf::from(local)
        .join(r"Microsoft\WindowsApps")
        .join(family);
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let names = read.flatten().map(|e| e.file_name());
    let mut v: Vec<String> = names.map(|n| n.to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// Where an app keeps what it saves.
pub fn data_folder(family: &str) -> Option<std::path::PathBuf> {
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("Packages").join(family))
}

fn ended(r: DeploymentResult) -> Result<(), String> {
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
    fn a_program_is_of_an_app_in_any_version() {
        let program = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_0.1.0.0_x64__8wekyb3d8bbwe\wt.exe";
        assert_eq!(
            family_of(program).as_deref(),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
        );
        assert_eq!(family_of(r"C:\Program Files\App\app.exe"), None);
        assert_eq!(family_of(r"C:\x\WindowsApps\app.exe"), None);
        // Reads only: it may not be installed.
        let _com = crate::com::init_sta();
        let id = app_of(program);
        println!("{id:?}");
        assert!(id.is_none_or(|i| i.starts_with("Microsoft.WindowsTerminal_8wekyb3d8bbwe!")));
    }

    #[test]
    fn files_of_uris() {
        assert_eq!(
            file_of("file:///C:/Program%20Files/WindowsApps/a.png").as_deref(),
            Some(r"C:\Program Files\WindowsApps\a.png")
        );
        assert_eq!(file_of("ms-appx:///a.png"), None);
    }
}
