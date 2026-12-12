//! Starting packaged ("Store") apps while Explorer does not run. Windows' shell starts them
//! through a class that only Explorer offers: without it everything that is opened as
//! `shell:AppsFolder\...`, or as a program in `WindowsApps`, fails with "Class not registered".
//! Desktop programs that merely come in a package (Claude, Windows Terminal, NVIDIA's control
//! panel) do not need it, and there are two documented ways around it:
//!
//! - the command an app may have for terminals (its execution alias, `claude-desktop.exe`),
//!   which Windows starts as it does any program, with the app's identity and data:
//!   <https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-extensions#alias>
//! - `Invoke-CommandInDesktopPackage`, for those without one:
//!   <https://learn.microsoft.com/en-us/powershell/module/appx/invoke-commandindesktoppackage>
//!
//! A program of a package is never started by its path alone: without its identity it would
//! not find what it saved. Apps that are no desktop programs (the Store, Windows' own
//! calculator, Realtek's Audio Console) live in windows of Explorer's, and so do those that are
//! a web page Windows hosts (`uap10:HostId`, no program of their own): there is no way without
//! it, and this says so ([`NEEDS_EXPLORER`]). The manifest tells them apart beforehand
//! ([`needs_explorer`]), so that what can't open now is left out of menus
//! ([`crate::handlers::list`], [`verbs_needing_explorer`]), and where CrowShell has a program
//! for the same thing, it is offered ([`known`]).
//!
//! What a package has is read from its manifest:
//! <https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-application>

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::Data::Xml::Dom::{XmlAttribute, XmlDocument, XmlElement};
use windows::Management::Deployment::PackageManager;
use windows::core::{HSTRING, Interface};

/// An app of a package, as its manifest has it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct App {
    id: String,
    /// Its program, in the package's folder.
    exe: String,
    /// A desktop program, which does not need Explorer.
    desktop: bool,
    /// The commands that start that very program, and other commands of the app.
    own: Vec<String>,
    others: Vec<String>,
    /// The links it opens, and how it is told of one (`-- "%1"`).
    links: Vec<(String, String)>,
    /// The class its notifications call it through (`ToastActivatorCLSID`).
    toast: Option<String>,
}

/// An app that is installed.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    family: String,
    /// The package's folder.
    dir: PathBuf,
    app: App,
    /// What it is told: the link that it opens.
    told: Option<String>,
}

/// The packaged app that `program` is: "shell:AppsFolder\Name_id!App", the path of its
/// program, or a link that it opens ("claude://..."). `None` for all else.
pub(crate) fn find(program: &str) -> Option<Found> {
    let program = program.trim().trim_matches('"');
    if let Some(scheme) = scheme(program) {
        let id = crate::defaults::store_app_of_links(scheme)?;
        let mut f = find(&format!(r"shell:AppsFolder\{id}"))?;
        let how = f.app.links.iter();
        let how = how.filter(|(s, _)| s.eq_ignore_ascii_case(scheme));
        f.told = Some(told(how.map(|(_, h)| &**h).next().unwrap_or(""), program));
        return Some(f);
    }
    let (family, want) = named(program)?;
    let m = PackageManager::new().ok()?;
    let found = m
        .FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(&family))
        .ok()?
        .into_iter()
        .next()?;
    let dir = PathBuf::from(found.InstalledPath().ok()?.to_string_lossy());
    let manifest = std::fs::read_to_string(dir.join("AppxManifest.xml")).ok()?;
    let app = apps(&manifest).ok()?.into_iter().find(|a| want.is(a))?;
    Some(Found {
        family,
        dir,
        app,
        told: None,
    })
}

/// The program of the packaged desktop app with this id ("Name_id!App"), which its windows are
/// of and which starts it ([`crate::shell::run`]). `None` of those that only Explorer can show.
/// Asks Windows: on a thread, and it needs COM.
pub fn program(id: &str) -> Option<String> {
    let f = find(&format!(r"shell:AppsFolder\{id}")).filter(|f| f.app.desktop)?;
    let p = f.dir.join(&f.app.exe).to_string_lossy().into_owned();
    // Not where that would start another app, or none (Windows' own in SystemApps).
    (find(&p)?.app.id == f.app.id).then_some(p)
}

/// Whether the packaged app with this id ("Name_id!App") is a desktop program, and the class
/// it is called through when its notifications are clicked, as its manifest has them; `None`
/// when it is not installed. Asks Windows: on a thread, and it needs COM.
/// <https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-desktop-toastnotificationactivation>
pub(crate) fn toast_activator(id: &str) -> Option<(bool, Option<String>)> {
    let f = find(&format!(r"shell:AppsFolder\{id}"))?;
    Some((f.app.desktop, f.app.toast))
}

/// What [`start`] (and so [`crate::shell::open`]) says of an app that only Explorer can open.
pub const NEEDS_EXPLORER: &str =
    "Windows can only open this kind of Store app while its own desktop runs";

pub(crate) fn needs_explorer_error() -> crate::Error {
    crate::Error::new(windows::Win32::Foundation::E_FAIL, NEEDS_EXPLORER)
}

/// Whether `e` says that an app can only open while Explorer runs.
pub fn is_needs_explorer(e: &crate::Error) -> bool {
    e.message().trim() == NEEDS_EXPLORER
}

/// Whether the packaged app with this id ("Name_id!App") is one that only Explorer can open:
/// no desktop program, but a UWP app or a web page that Windows hosts. `false` for all else,
/// also for what is not installed. Asks Windows: on a thread, and it needs COM.
pub fn needs_explorer(id: &str) -> bool {
    id.contains('!') && find(&format!(r"shell:AppsFolder\{id}")).is_some_and(|f| !f.app.desktop)
}

/// The same while Explorer doesn't run: an app that can't open now.
pub fn cannot_open_now(id: &str) -> bool {
    crate::taskbar::primary().is_none() && needs_explorer(id)
}

/// The commands packaged apps add to the menu of files like `path` ("Edit with Photos") that
/// only Explorer can carry out, by their verbs ("edit"), while it doesn't run. A kind of file
/// names the apps that open it (`HKCR\.jpg\OpenWithProgids`); a packaged app's are "AppX..."
/// and each of their verbs names its app (`AppUserModelID`). A verb that something else has
/// for this kind of file too is kept. Reads the registry and asks Windows: worker threads,
/// with COM.
pub fn verbs_needing_explorer(path: &Path) -> Vec<String> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT as ROOT;
    let Some(ext) = path
        .extension()
        .filter(|_| crate::taskbar::primary().is_none())
    else {
        return Vec::new();
    };
    let ext = format!(".{}", ext.to_string_lossy());
    let mut ids = Vec::new();
    crate::startup::values(ROOT, &format!(r"{ext}\OpenWithProgids"), |name, _, _| {
        ids.push(name.to_string())
    });
    let mut verbs: Vec<(String, Option<String>)> = Vec::new();
    for id in ids.iter().filter(|i| is_package_id(i)) {
        let shell = format!(r"{id}\Shell");
        for verb in crate::installed::subkeys(ROOT, &shell) {
            let app =
                crate::sysinfo::reg_string(ROOT, &format!(r"{shell}\{verb}"), "AppUserModelID");
            verbs.push((verb, app));
        }
    }
    // What the kind of file has by itself, from programs that are no package.
    let default = crate::sysinfo::reg_string(ROOT, &ext, "");
    let perceived = crate::sysinfo::reg_string(ROOT, &ext, "PerceivedType");
    let choice = |key: &str| {
        let user = windows::Win32::System::Registry::HKEY_CURRENT_USER;
        let at =
            format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}\{key}");
        crate::sysinfo::reg_string(user, &at, "ProgId")
    };
    let chosen = [choice("UserChoice"), choice(r"UserChoiceLatest\ProgId")];
    let mut programs: Vec<String> = chosen.into_iter().flatten().collect();
    programs.extend(default);
    let others: Vec<String> = other_shells(&ext, &programs, perceived.as_deref())
        .into_iter()
        .flat_map(|k| crate::installed::subkeys(ROOT, &k))
        .collect();
    let mut asked = std::collections::HashMap::new();
    let mut needs = |app: &str| {
        *asked
            .entry(app.to_string())
            .or_insert_with(|| needs_explorer(app))
    };
    drop_verbs(verbs, &others, &mut needs)
}

/// Where the menu of a file of this kind (`.jpg`) has commands of programs that are no package:
/// the programs `ids` (the user's choice, the kind's own), the kind itself, its kind of
/// content (`image`), every file. (Pure; unit tested.)
/// <https://learn.microsoft.com/en-us/windows/win32/shell/fa-progids>
/// <https://learn.microsoft.com/en-us/windows/win32/shell/fa-perceivedtypes>
fn other_shells(ext: &str, ids: &[String], perceived: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = (ids.iter())
        .filter(|i| !i.is_empty() && !is_package_id(i))
        .map(|i| format!(r"{i}\Shell"))
        .collect();
    out.push(format!(r"{ext}\Shell"));
    out.push(format!(r"SystemFileAssociations\{ext}\Shell"));
    if let Some(p) = perceived.filter(|p| !p.is_empty()) {
        out.push(format!(r"SystemFileAssociations\{p}\Shell"));
    }
    out.push(r"*\Shell".into());
    out.push(r"AllFilesystemObjects\Shell".into());
    out.dedup();
    out
}

/// A programmatic id that a package registered ("AppX5x2fk3..."). (Pure; unit tested.)
fn is_package_id(id: &str) -> bool {
    id.len() > 4 && id.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("appx"))
}

/// Of the verbs of packages and their apps, those to leave out: of an app that `needs`
/// Explorer, and not one that `others` have as well. Each once. (Pure; unit tested.)
fn drop_verbs(
    verbs: Vec<(String, Option<String>)>,
    others: &[String],
    needs: &mut impl FnMut(&str) -> bool,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (verb, app) in verbs {
        let has = |v: &[String]| v.iter().any(|o| o.eq_ignore_ascii_case(&verb));
        if app.is_some_and(|a| needs(&a)) && !has(others) && !has(&out) {
            out.push(verb);
        }
    }
    out
}

/// A packaged app that only Explorer can open, as Windows calls it, and what CrowShell has in
/// its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub name: &'static str,
    pub ours: Option<Ours>,
}

/// One of CrowShell's programs, what it is told, and what it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ours {
    pub program: &'static str,
    pub args: &'static str,
    pub name: &'static str,
}

const fn ours(program: &'static str, args: &'static str, name: &'static str) -> Option<Ours> {
    Some(Ours {
        program,
        args,
        name,
    })
}

const SETTINGS: &str = "crowshell-settings.exe";

/// Windows' packaged apps by their package's name (before the publisher's id).
#[rustfmt::skip]
const KNOWN: &[(&str, &str, Option<Ours>)] = &[
    ("microsoft.windowsstore", "Microsoft Store", None),
    ("microsoft.zunemusic", "Media Player", ours("crowshell-player.exe", "", "Player")),
    ("microsoft.zunevideo", "Movies & TV", ours("crowshell-player.exe", "", "Player")),
    ("microsoft.windows.photos", "Photos", ours("crowshell-photos.exe", "", "Photos")),
    ("microsoft.mspaint", "Paint 3D", ours("crowshell-paint.exe", "", "Paint")),
    ("microsoft.windowscalculator", "Calculator", ours("crowshell-calc.exe", "", "Calculator")),
    ("microsoft.windowsalarms", "Clock", ours("crowshell-clock.exe", "", "Clock")),
    ("microsoft.windowssoundrecorder", "Sound Recorder", ours("crowshell-recorder.exe", "", "Recorder")),
    ("microsoft.microsoftstickynotes", "Sticky Notes", ours("crowshell-notes.exe", "--list", "Sticky Notes")),
    ("microsoft.sechealthui", "Windows Security", ours(SETTINGS, "virus-protection", "Settings' Virus protection")),
    ("realteksemiconductorcorp.realtekaudiocontrol", "Realtek Audio Console", ours(SETTINGS, "sound", "Settings' Sound")),
    ("microsoftcorporationii.windowshdrcalibration", "HDR Calibration", ours(SETTINGS, "display", "Settings' Display")),
    ("microsoft.windows.narratorquickstart", "Narrator", ours(SETTINGS, "accessibility", "Settings' Accessibility")),
    ("windows.immersivecontrolpanel", "Settings", ours(SETTINGS, "", "Settings")),
    ("clipchamp.clipchamp", "Clipchamp", None),
    ("microsoft.windowscamera", "Camera", None),
    ("microsoft.windowsmaps", "Maps", None),
    ("microsoft.bingweather", "Weather", None),
    ("microsoft.bingnews", "News", None),
    ("microsoft.windowscommunicationsapps", "Mail and Calendar", None),
    ("microsoft.people", "People", None),
    ("microsoft.getstarted", "Tips", None),
    ("microsoft.windowsfeedbackhub", "Feedback Hub", None),
    ("microsoft.yourphone", "Phone Link", None),
    ("microsoft.xboxapp", "Xbox Console Companion", None),
];

/// What is known of the packaged app that `what` is: its id ("Name_id!App"), or that as
/// "shell:AppsFolder\...". (Pure; unit tested.)
pub fn known(what: &str) -> Option<Known> {
    let what = what.trim().trim_matches('"');
    let id = what.rsplit('\\').next().unwrap_or(what);
    let (family, _) = id.split_once('!')?;
    let (name, _) = family.split_once('_')?;
    let found = KNOWN.iter().find(|k| k.0.eq_ignore_ascii_case(name))?;
    Some(Known {
        name: found.1,
        ours: found.2,
    })
}

/// The scheme of a link: "claude" of "claude://login?x". Not that of a path, of something of
/// the shell's or of a web page. (Pure; unit tested.)
fn scheme(link: &str) -> Option<&str> {
    let (s, rest) = link.split_once(':')?;
    let plain = s.len() > 1
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let others = ["shell", "http", "https", "file"];
    (plain && !rest.is_empty() && !others.iter().any(|o| s.eq_ignore_ascii_case(o))).then_some(s)
}

/// What an app is told of a link, by its manifest's words for it: the link by itself, where
/// there are none. It is one argument, whatever is in it. (Pure; unit tested.)
fn told(how: &str, link: &str) -> String {
    let link = link.replace('"', "%22").replace('\\', "%5C");
    match how.contains("%1") {
        true => how.replace("%1", &link),
        false => format!("\"{link}\""),
    }
}

/// Which app of a package is meant.
#[derive(Debug, PartialEq, Eq)]
enum Want {
    Id(String),
    Program(String),
}

impl Want {
    fn is(&self, a: &App) -> bool {
        match self {
            Want::Id(id) => a.id.eq_ignore_ascii_case(id),
            Want::Program(p) => a.exe.eq_ignore_ascii_case(p),
        }
    }
}

/// The package's family and the app in it. (Pure; unit tested.)
fn named(program: &str) -> Option<(String, Want)> {
    const APPS: &str = r"shell:appsfolder\";
    let start = program.get(..APPS.len());
    if start.is_some_and(|s| s.eq_ignore_ascii_case(APPS)) {
        let (family, id) = program[APPS.len()..].split_once('!')?;
        return Some((family.to_string(), Want::Id(id.to_string())));
    }
    let (family, rest) = crate::packages::program_of(program)?;
    Some((family, Want::Program(rest.replace('/', "\\"))))
}

/// Starts it. An error where there is no way without Explorer.
pub(crate) fn start(f: &Found, args: &str) -> crate::Result<()> {
    if !f.app.desktop {
        return Err(needs_explorer_error());
    }
    let args = f.told.as_deref().unwrap_or(args);
    // What is started may come to the front, as when the shell starts it.
    crate::hwnd::allow_any_foreground();
    let command = |names: &[String]| {
        let mut files = names.iter().filter_map(|n| alias_file(&f.family, n));
        files.any(|p| match run_alias(&p, args) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("{} didn't start: {e}", p.display());
                false
            }
        })
    };
    if command(&f.app.own) {
        return Ok(());
    }
    in_package(f, args).or_else(|e| command(&f.app.others).then_some(()).ok_or(e))
}

/// Where an app's command is; the user may have turned it off.
fn alias_file(family: &str, name: &str) -> Option<PathBuf> {
    // (A name, not a path.)
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return None;
    }
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join(r"Microsoft\WindowsApps")
        .join(family)
        .join(name);
    // It is a link only Windows can follow: there, but not a file to look into.
    p.symlink_metadata().is_ok().then_some(p)
}

fn run_alias(file: &Path, args: &str) -> std::io::Result<()> {
    let mut c = std::process::Command::new(file);
    c.raw_arg(args);
    if let Some(home) = std::env::var_os("USERPROFILE") {
        c.current_dir(home);
    }
    c.spawn().map(|_| ())
}

/// Starts the app's program as a part of its package. Takes a moment: PowerShell does it.
fn in_package(f: &Found, args: &str) -> crate::Result<()> {
    // What there is to start is in the environment, so that nothing of it is read as a script.
    const SCRIPT: &str = "$a = @{}; if ($env:CROW_ARGS) { $a.Args = $env:CROW_ARGS }; \
         Invoke-CommandInDesktopPackage -PackageFamilyName $env:CROW_FAMILY \
         -AppId $env:CROW_APP -Command $env:CROW_EXE @a -ErrorAction Stop";
    let exe = f.dir.join(&f.app.exe);
    let env = [
        ("CROW_FAMILY", f.family.as_str()),
        ("CROW_APP", f.app.id.as_str()),
        ("CROW_EXE", &*exe.to_string_lossy()),
        ("CROW_ARGS", args),
    ];
    let shell = crate::elevated::system32(r"WindowsPowerShell\v1.0\powershell.exe");
    let told = format!(
        "-NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -Command {}",
        crate::elevated::quoted(SCRIPT)
    );
    match crate::elevated::quietly_with(&shell, &told, &env)? {
        0 => Ok(()),
        _ => Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "Windows didn't start this app",
        )),
    }
}

/// The apps of a package's manifest.
fn apps(manifest: &str) -> crate::Result<Vec<App>> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(manifest.trim_start_matches('\u{feff}')))?;
    let all = doc.SelectNodes(&HSTRING::from("//*[local-name()='Application']"))?;
    let all = all.into_iter().filter_map(|n| n.cast::<XmlElement>().ok());
    Ok(all.filter_map(|e| app(&e)).collect())
}

fn app(e: &XmlElement) -> Option<App> {
    let id = attribute(e, "Id")?;
    // Without one it is a web page that Windows' shell hosts ("uap10:HostId").
    let exe = attribute(e, "Executable").unwrap_or_default();
    let exe = exe.replace('/', "\\");
    let full_trust = attribute(e, "EntryPoint")
        .is_some_and(|p| p.eq_ignore_ascii_case("Windows.FullTrustApplication"));
    let classic = attribute(e, "RuntimeBehavior").is_some_and(|b| {
        ["packagedClassicApp", "win32App"]
            .iter()
            .any(|k| b.eq_ignore_ascii_case(k))
    });
    let desktop = !exe.is_empty() && (full_trust || classic);
    let (mut own, mut others) = (Vec::new(), Vec::new());
    for x in below(e, ".//*[local-name()='Extension']") {
        if attribute(&x, "Category").as_deref() != Some("windows.appExecutionAlias") {
            continue;
        }
        let its = attribute(&x, "Executable").map(|p| p.replace('/', "\\"));
        let same = its.is_none_or(|p| p.eq_ignore_ascii_case(&exe));
        for a in below(&x, ".//*[local-name()='ExecutionAlias']") {
            let Some(name) = attribute(&a, "Alias") else {
                continue;
            };
            match same {
                true => own.push(name),
                false => others.push(name),
            }
        }
    }
    let links = below(e, ".//*[local-name()='Protocol']").into_iter();
    let links = links.filter_map(|p| {
        let how = attribute(&p, "Parameters").unwrap_or_default();
        Some((attribute(&p, "Name")?, how))
    });
    let links = links.collect();
    // The one called as the program is comes first ("wsl.exe", not "bash.exe").
    let file = exe.rsplit('\\').next().unwrap_or(&exe);
    own.sort_by_key(|n| !n.eq_ignore_ascii_case(file));
    let mut toast = below(e, ".//*[local-name()='ToastNotificationActivation']").into_iter();
    let toast = toast.find_map(|t| attribute(&t, "ToastActivatorCLSID"));
    Some(App {
        id,
        exe,
        desktop,
        own,
        others,
        links,
        toast,
    })
}

fn below(e: &XmlElement, path: &str) -> Vec<XmlElement> {
    e.SelectNodes(&HSTRING::from(path))
        .map(|l| l.into_iter().filter_map(|n| n.cast().ok()).collect())
        .unwrap_or_default()
}

/// An attribute by its name, whatever the prefix of its namespace ("uap10:RuntimeBehavior").
fn attribute(e: &XmlElement, name: &str) -> Option<String> {
    let all = e.Attributes().ok()?;
    all.into_iter().find_map(|n| {
        let a: XmlAttribute = n.cast().ok()?;
        let full = a.Name().ok()?.to_string_lossy();
        let plain = full.rsplit(':').next().unwrap_or(&full);
        // ("xmlns:Id" is none.)
        let named = plain == name && !full.starts_with("xmlns");
        named.then(|| a.Value().ok().map(|v| v.to_string_lossy()))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3"
  xmlns:uap5="http://schemas.microsoft.com/appx/manifest/uap/windows10/5"
  xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
  xmlns:desktop="http://schemas.microsoft.com/appx/manifest/desktop/windows10">
  <Applications>
    <Application Id="Claude" Executable="app\Claude.exe" EntryPoint="Windows.FullTrustApplication">
      <Extensions>
        <uap5:Extension Category="windows.appExecutionAlias" Executable="app\Claude.exe">
          <uap5:AppExecutionAlias><uap5:ExecutionAlias Alias="claude-desktop.exe"/></uap5:AppExecutionAlias>
        </uap5:Extension>
        <uap3:Extension Category="windows.protocol"><uap3:Protocol Name="claude" Parameters="-- &quot;%1&quot;"/></uap3:Extension>
        <desktop:Extension Category="windows.toastNotificationActivation">
          <desktop:ToastNotificationActivation ToastActivatorCLSID="7a1c2bd3-0e54-4f2a-9d3b-5c6e7f8a9b0c"/>
        </desktop:Extension>
      </Extensions>
    </Application>
    <Application Id="App" Executable="Terminal.exe" EntryPoint="Windows.FullTrustApplication">
      <Extensions>
        <uap3:Extension Category="windows.appExecutionAlias" Executable="wt.exe">
          <uap3:AppExecutionAlias><desktop:ExecutionAlias Alias="wt.exe"/></uap3:AppExecutionAlias>
        </uap3:Extension>
      </Extensions>
    </Application>
    <Application Id="Helper" Executable="help/me.exe" uap10:RuntimeBehavior="win32App"/>
    <Application Id="Store" Executable="WinStore.exe" EntryPoint="Store.App"/>
    <Application Id="Web" uap10:HostId="EdgeWebView" uap10:Parameters="https://x"/>
    <Application Id="Hosted" uap10:HostId="Python" uap10:RuntimeBehavior="win32App"/>
  </Applications>
</Package>"#;

    #[test]
    fn a_manifest_says_how_an_app_starts() {
        let _com = crate::com::init_mta();
        let v = apps(&format!("\u{feff}{MANIFEST}")).unwrap();
        assert_eq!(v[0].links, [("claude".into(), "-- \"%1\"".into())]);
        let toast = v[0].toast.as_deref();
        assert_eq!(toast, Some("7a1c2bd3-0e54-4f2a-9d3b-5c6e7f8a9b0c"));
        assert!(v[1..].iter().all(|a| a.toast.is_none()));
        let names = |v: &[String]| v.join(",");
        let got: Vec<_> = v
            .iter()
            .map(|a| (&*a.id, &*a.exe, a.desktop, names(&a.own), names(&a.others)))
            .collect();
        let s = |s: &str| s.to_string();
        assert_eq!(
            got,
            [
                (
                    "Claude",
                    r"app\Claude.exe",
                    true,
                    s("claude-desktop.exe"),
                    s("")
                ),
                ("App", "Terminal.exe", true, s(""), s("wt.exe")),
                ("Helper", r"help\me.exe", true, s(""), s("")),
                ("Store", "WinStore.exe", false, s(""), s("")),
                ("Web", "", false, s(""), s("")),
                ("Hosted", "", false, s(""), s("")),
            ]
        );
    }

    #[test]
    fn what_only_explorer_opens_is_told() {
        let _com = crate::com::init_mta();
        let e = needs_explorer_error();
        assert!(is_needs_explorer(&e), "{}", e.message());
        let other = crate::Error::new(windows::Win32::Foundation::E_FAIL, "Something else");
        assert!(!is_needs_explorer(&other));
        assert!(!needs_explorer("notepad.exe"));
        assert!(!needs_explorer(""));
    }

    #[test]
    fn windows_apps_are_known_with_ours() {
        let k = known(r"shell:AppsFolder\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic");
        let k = k.unwrap();
        assert_eq!(k.name, "Media Player");
        assert_eq!(k.ours.unwrap().program, "crowshell-player.exe");
        let store = known("Microsoft.WindowsStore_8wekyb3d8bbwe!App").unwrap();
        assert_eq!((store.name, store.ours), ("Microsoft Store", None));
        let audio = known("RealtekSemiconductorCorp.RealtekAudioControl_dt26b99r8h8gj!App");
        assert_eq!(audio.unwrap().ours.unwrap().args, "sound");
        for other in [
            "Microsoft.WindowsStoreX_8wekyb3d8bbwe!App",
            "Microsoft.WindowsStore",
            "Claude_pzs8sxrjxfjjc!Claude",
            r"C:\Program Files\App\app.exe",
            "",
        ] {
            assert_eq!(known(other), None, "{other}");
        }
        // Every program offered is one of CrowShell's.
        for (_, _, o) in KNOWN {
            assert!(o.is_none_or(|o| o.program.starts_with("crowshell-")));
        }
    }

    #[test]
    fn verbs_of_apps_that_need_explorer_go() {
        assert!(is_package_id("AppX5x2fk3tx27n2bc1073v687w94p448779"));
        assert!(is_package_id("appxabc"));
        for other in ["AppX", "jpegfile", "PhotoViewer.FileAssoc.Tiff", "", "Ap"] {
            assert!(!is_package_id(other), "{other}");
        }
        let v = |verb: &str, app: Option<&str>| (verb.to_string(), app.map(String::from));
        let verbs = vec![
            v("edit", Some("Photos_x!App")),
            v("Edit", Some("Photos_x!App")),
            v("print", Some("Photos_x!App")),
            v("Install", Some("Installer_x!App")),
            v("open", None),
            v("share", Some("Clipchamp_x!App")),
        ];
        let others = ["PRINT".to_string()];
        let mut asked = Vec::new();
        let mut needs = |a: &str| {
            asked.push(a.to_string());
            a != "Installer_x!App"
        };
        let out = drop_verbs(verbs, &others, &mut needs);
        assert_eq!(out, ["edit", "share"]);
    }

    /// A verb a program that is no package offers too stays: the user's choice
    /// (also an `Applications\x.exe`), the kind of content's (Paint's Edit of every picture), every file's.
    #[test]
    fn verbs_of_other_programs_stay() {
        let ids = [
            "Applications\\paintdotnet.exe".to_string(),
            "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc".into(),
            "jpegfile".into(),
            String::new(),
        ];
        assert_eq!(
            other_shells(".jpg", &ids, Some("image")),
            [
                "Applications\\paintdotnet.exe\\Shell",
                "jpegfile\\Shell",
                ".jpg\\Shell",
                "SystemFileAssociations\\.jpg\\Shell",
                "SystemFileAssociations\\image\\Shell",
                "*\\Shell",
                "AllFilesystemObjects\\Shell",
            ]
        );
        assert_eq!(other_shells(".x", &[], Some("")).len(), 4);
        // Photos' Edit needs Explorer, but Paint edits every picture: it stays.
        let verbs = vec![("edit".to_string(), Some("Photos_x!App".to_string()))];
        let others = ["Edit".to_string()];
        assert!(drop_verbs(verbs, &others, &mut |_| true).is_empty());
    }

    #[test]
    fn apps_go_by_their_id_or_program() {
        let id = |s: &str| Want::Id(s.into());
        assert_eq!(
            named(r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude"),
            Some(("Claude_pzs8sxrjxfjjc".into(), id("Claude")))
        );
        assert_eq!(
            named(r"C:\Program Files\WindowsApps\Claude_1.2.3.4_x64__pzs8sxrjxfjjc\app\Claude.exe"),
            Some((
                "Claude_pzs8sxrjxfjjc".into(),
                Want::Program(r"app\Claude.exe".into())
            ))
        );
        for other in [
            r"shell:AppsFolder\Microsoft.Windows.Explorer",
            r"shell:AppsFolder\{6D809377-6AF0-444B-8957-A3773F02200E}\App\app.exe",
            r"C:\Program Files\App\app.exe",
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe",
            "https://example.com/!",
            "notepad.exe",
            "",
        ] {
            assert_eq!(named(other), None, "{other}");
        }
    }

    #[test]
    fn links_go_to_their_app() {
        assert_eq!(scheme("claude://login?a=b:c"), Some("claude"));
        assert_eq!(scheme("ms-windows-store:home"), Some("ms-windows-store"));
        for other in [
            r"C:\a",
            "https://a.b",
            "HTTP://a",
            "file:///C:/a",
            r"shell:AppsFolder\a!b",
            "::{645FF040-5081-101B-9F08-00AA002F954E}",
            "claude:",
            "a b:c",
            "notepad.exe",
            "",
        ] {
            assert_eq!(scheme(other), None, "{other}");
        }
        assert_eq!(told(r#"-- "%1""#, "claude://x"), r#"-- "claude://x""#);
        assert_eq!(told("", r#"a:b" --evil \"#), r#""a:b%22 --evil %5C""#);
    }

    /// What the Store apps of this PC are (reads only):
    /// `cargo test -p crow-win32 storeapps::tests::tells_this_pcs_apps -- --ignored --exact --nocapture`
    #[test]
    #[ignore]
    fn tells_this_pcs_apps() {
        let _com = crate::com::init_sta();
        let all = PackageManager::new()
            .unwrap()
            .FindPackagesByUserSecurityId(&HSTRING::new())
            .unwrap();
        for link in ["claude://x", "nothing-opens-this://x"] {
            let f = find(link);
            println!("{link}: {:?}", f.map(|f| (f.app.id, f.told)));
        }
        for p in all {
            let Ok(dir) = p.InstalledPath() else { continue };
            let file = Path::new(&dir.to_string_lossy()).join("AppxManifest.xml");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let family = p.Id().unwrap().FamilyName().unwrap().to_string_lossy();
            for a in apps(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display())) {
                let id = format!(r"shell:AppsFolder\{family}!{}", a.id);
                let f = find(&id).unwrap_or_else(|| panic!("{id} is not found"));
                let there = f.app.own.iter().all(|n| alias_file(&family, n).is_some());
                println!(
                    "{family}!{}: desktop {}, {:?} {there}",
                    a.id, a.desktop, a.own
                );
                // What is pinned of it is found again as the same app.
                if let Some(file) = program(&format!("{family}!{}", a.id)) {
                    println!("    {file}");
                    assert!(find(&file).is_some(), "{file}");
                }
            }
        }
    }

    /// Starts Windows' package manager for a moment, which shows no window:
    /// `cargo test -p crow-win32 storeapps::tests::starts_an_app -- --ignored --exact`
    #[test]
    #[ignore]
    fn starts_an_app() {
        let _com = crate::com::init_sta();
        let f = find(r"shell:AppsFolder\Microsoft.DesktopAppInstaller_8wekyb3d8bbwe!winget");
        start(&f.unwrap(), "--version").unwrap();
    }

    /// Opens the app named in `CROWSHELL_TEST_OPEN` as the dock does. It is seen: only when
    /// the user is asked.
    #[test]
    #[ignore]
    fn opens_an_app() {
        let Ok(app) = std::env::var("CROWSHELL_TEST_OPEN") else {
            return;
        };
        let _com = crate::com::init_sta();
        println!("Explorer: {}", crate::taskbar::primary().is_some());
        crate::shell::open(&app).unwrap();
    }

    /// Nothing is seen of it: Windows' `rundll32` ends at once when it is told nothing.
    #[test]
    #[ignore]
    fn starts_a_program_in_a_package() {
        let _com = crate::com::init_sta();
        let mut f = find(
            r"shell:AppsFolder\NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj!NVIDIACorp.NVIDIAControlPanel",
        )
        .unwrap();
        f.app.exe = crate::elevated::system32("rundll32.exe");
        in_package(&f, "").unwrap();
        f.app.id = "None'; exit 0; '".into();
        assert!(in_package(&f, "").is_err());
    }
}
