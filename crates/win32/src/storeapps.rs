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
//! calculator) live in windows of Explorer's: there is no way without it, and this says so.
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
        return Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "Windows can only open this kind of Store app while its own desktop runs",
        ));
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
    let (id, exe) = (attribute(e, "Id")?, attribute(e, "Executable")?);
    let exe = exe.replace('/', "\\");
    let desktop = attribute(e, "EntryPoint")
        .is_some_and(|p| p.eq_ignore_ascii_case("Windows.FullTrustApplication"))
        || attribute(e, "RuntimeBehavior").is_some_and(|b| {
            ["packagedClassicApp", "win32App"]
                .iter()
                .any(|k| b.eq_ignore_ascii_case(k))
        });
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
    Some(App {
        id,
        exe,
        desktop,
        own,
        others,
        links,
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
  </Applications>
</Package>"#;

    #[test]
    fn a_manifest_says_how_an_app_starts() {
        let _com = crate::com::init_mta();
        let v = apps(&format!("\u{feff}{MANIFEST}")).unwrap();
        assert_eq!(v[0].links, [("claude".into(), "-- \"%1\"".into())]);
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
            ]
        );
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
