//! The antivirus: which one it is (as Security Center knows it), and Microsoft Defender's
//! state, scans, findings, quarantine and exclusions, through its WMI classes and its command
//! line tool. What protects the PC is only read here, never switched: Defender's tamper
//! protection refuses that to programs, as it should. Blocks: worker threads with COM only.
//!
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/defender/msft-mpcomputerstatus>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/defender/msft-mppreference>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/defender/msft-mpthreatdetection>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/defender/msft-mpthreat>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/defender/msft-mpwdoscan>
//! - <https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/iwscapi/nn-iwscapi-iwscproductlist>

use std::path::PathBuf;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::SecurityCenter::{
    IWSCProductList, WSC_SECURITY_PRODUCT_OUT_OF_DATE, WSC_SECURITY_PRODUCT_STATE_EXPIRED,
    WSC_SECURITY_PRODUCT_STATE_ON, WSC_SECURITY_PRODUCT_STATE_SNOOZED,
    WSC_SECURITY_PROVIDER_ANTIVIRUS, WSCProductList,
};

use crate::elevated;
use crate::hw::wmi::{Answer, Arg, Value, Wmi};

const NAMESPACE: &str = r"root\Microsoft\Windows\Defender";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Running {
    On,
    Off,
    /// Off for a while.
    Snoozed,
    /// No longer paid for.
    Expired,
}

/// An antivirus Windows knows of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub name: String,
    pub running: Running,
    pub up_to_date: bool,
}

impl Product {
    pub fn is_defender(&self) -> bool {
        self.name.contains("Defender")
    }
}

/// The antivirus programs Security Center knows of.
pub fn products() -> crate::Result<Vec<Product>> {
    let mut v = Vec::new();
    // SAFETY: COM is initialized on this thread; interfaces are released on drop.
    unsafe {
        let list: IWSCProductList = CoCreateInstance(&WSCProductList, None, CLSCTX_INPROC_SERVER)?;
        list.Initialize(WSC_SECURITY_PROVIDER_ANTIVIRUS)?;
        for i in 0..list.Count()? {
            let p = list.get_Item(i as u32)?;
            let state = p.ProductState()?;
            v.push(Product {
                name: String::from_utf16_lossy(&p.ProductName()?),
                running: match state {
                    WSC_SECURITY_PRODUCT_STATE_ON => Running::On,
                    WSC_SECURITY_PRODUCT_STATE_SNOOZED => Running::Snoozed,
                    WSC_SECURITY_PRODUCT_STATE_EXPIRED => Running::Expired,
                    _ => Running::Off,
                },
                up_to_date: p
                    .SignatureStatus()
                    .is_ok_and(|s| s != WSC_SECURITY_PRODUCT_OUT_OF_DATE),
            });
        }
    }
    Ok(v)
}

/// What Defender does. `None`: it doesn't say. Times are FILETIMEs (UTC).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// "Normal", "Passive Mode", "Not running" ...
    pub mode: String,
    pub realtime: Option<bool>,
    pub behavior: Option<bool>,
    /// What is downloaded or opened from elsewhere.
    pub downloads: Option<bool>,
    pub network: Option<bool>,
    pub tamper: Option<bool>,
    /// Asks Microsoft about what it doesn't know (0 is no).
    pub cloud: Option<u32>,
    /// Sends files it doesn't know (0 asks, 1 the harmless, 2 never, 3 all).
    pub samples: Option<u32>,
    /// Apps nobody wants: 0 off, 1 on, 2 only noted.
    pub unwanted: Option<u32>,
    /// Programs that may not change the user's folders: 0 off, 1 on, 2 only noted ...
    pub folders: Option<u32>,
    pub version: String,
    pub definitions: String,
    pub updated: Option<u64>,
    pub quick_scan: Option<u64>,
    pub full_scan: Option<u64>,
    /// Something is only gone after a restart.
    pub restart: bool,
    /// Left out of scans; `None` when only an administrator may know.
    pub exclusions: Option<Vec<Exclusion>>,
}

impl Status {
    /// Another antivirus does its work.
    pub fn idle(&self) -> bool {
        self.mode != "Normal"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// A file or folder.
    Path,
    /// What a program opens.
    Program,
    /// A kind of file.
    Extension,
    Address,
    /// Not of scans: a folder that ransomware protection guards.
    Guarded,
    /// A program it lets change the guarded folders.
    Trusted,
}

impl Left {
    const ALL: [Left; 4] = [Left::Path, Left::Program, Left::Extension, Left::Address];

    /// Defender's name for a list of them.
    pub fn name(self) -> &'static str {
        match self {
            Left::Path => "ExclusionPath",
            Left::Program => "ExclusionProcess",
            Left::Extension => "ExclusionExtension",
            Left::Address => "ExclusionIpAddress",
            Left::Guarded => "ControlledFolderAccessProtectedFolders",
            Left::Trusted => "ControlledFolderAccessAllowedApplications",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let more = [Left::Guarded, Left::Trusted];
        let mut all = Self::ALL.into_iter().chain(more);
        all.find(|l| l.name() == name)
    }
}

/// Something left out of scans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    pub kind: Left,
    pub what: String,
}

impl Exclusion {
    /// All of a drive, or of Windows.
    pub fn is_wide(&self) -> bool {
        let w = self.what.trim_end_matches(['\\', '*']);
        self.kind == Left::Path
            && (w.len() <= 2
                || w.eq_ignore_ascii_case(r"C:\Windows")
                || w.eq_ignore_ascii_case(r"C:\Users"))
    }
}

/// A CIM date and time ("20261209195542.000000+060") as a FILETIME. (Pure; unit tested.)
/// <https://learn.microsoft.com/en-us/windows/win32/wmisdk/cim-datetime>
fn cim_time(s: &str) -> Option<u64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (year, month, day) = (n(0, 4)?, n(4, 6)?, n(6, 8)?);
    let (hour, minute, second) = (n(8, 10)?, n(10, 12)?, n(12, 14)?);
    let zone = n(21, 25).unwrap_or(0);
    let days = crate::clock::day_number(year as u16, month as u16, day as u16)
        - crate::clock::day_number(1601, 1, 1);
    let seconds = (days * 24 + hour) * 3600 + (minute - zone) * 60 + second;
    (seconds > 0).then_some(seconds as u64 * 10_000_000)
}

fn time(v: &Value) -> Option<u64> {
    cim_time(v.text()?)
}

fn text(v: &Value) -> String {
    v.text().unwrap_or_default().to_string()
}

/// What Defender does; an error when it isn't there.
pub fn status() -> crate::Result<Status> {
    let w = Wmi::connect(NAMESPACE)?;
    let one = |class: &str, props: &[&str]| -> crate::Result<Vec<Value>> {
        let rows = w.query(&format!("SELECT * FROM {class}"), props)?;
        rows.into_iter().next().ok_or_else(crate::Error::empty)
    };
    let s = one(
        "MSFT_MpComputerStatus",
        &[
            "AMRunningMode",
            "RealTimeProtectionEnabled",
            "BehaviorMonitorEnabled",
            "IoavProtectionEnabled",
            "NISEnabled",
            "IsTamperProtected",
            "AMProductVersion",
            "AntivirusSignatureVersion",
            "AntivirusSignatureLastUpdated",
            "QuickScanEndTime",
            "FullScanEndTime",
            "RebootRequired",
        ],
    )?;
    let lists: Vec<&str> = Left::ALL.iter().map(|l| l.name()).collect();
    let mut names = vec![
        "MAPSReporting",
        "SubmitSamplesConsent",
        "PUAProtection",
        "EnableControlledFolderAccess",
    ];
    names.extend(&lists);
    let p = one("MSFT_MpPreference", &names).unwrap_or_default();
    let number = |i: usize| p.get(i).and_then(Value::number).map(|n| n as u32);
    let mut exclusions = Vec::new();
    let mut hidden = p.is_empty();
    for (kind, v) in Left::ALL.into_iter().zip(p.iter().skip(4)) {
        for what in v.list() {
            // "N/A: Must be an administrator to view exclusions"
            hidden |= what.starts_with("N/A:");
            exclusions.push(Exclusion {
                kind,
                what: what.clone(),
            });
        }
    }
    Ok(Status {
        mode: text(&s[0]),
        realtime: s[1].yes(),
        behavior: s[2].yes(),
        downloads: s[3].yes(),
        network: s[4].yes(),
        tamper: s[5].yes(),
        version: text(&s[6]),
        definitions: text(&s[7]),
        updated: time(&s[8]),
        quick_scan: time(&s[9]),
        full_scan: time(&s[10]),
        restart: s[11].yes() == Some(true),
        cloud: number(0),
        samples: number(1),
        unwanted: number(2),
        folders: number(3),
        exclusions: (!hidden).then_some(exclusions),
    })
}

/// What became of something that was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Became {
    /// Nothing was done about it yet.
    Found,
    Cleaned,
    Quarantined,
    Removed,
    /// The user said it may stay.
    Allowed,
    Blocked,
    /// It couldn't be cleaned, put away or removed.
    Failed,
    Unknown,
}

impl Became {
    /// From `ThreatStatusID`.
    fn of(n: u32) -> Self {
        match n {
            1 => Became::Found,
            2 => Became::Cleaned,
            3 => Became::Quarantined,
            4 => Became::Removed,
            5 => Became::Allowed,
            6 => Became::Blocked,
            102..=105 | 107 => Became::Failed,
            _ => Became::Unknown,
        }
    }
}

/// Something that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub name: String,
    /// 0 unknown, 1 low, 2 moderate, 4 high, 5 severe.
    pub severity: u32,
    pub status: u32,
    /// Seconds... as a FILETIME (UTC).
    pub when: Option<u64>,
    /// It is still there.
    pub active: bool,
    pub places: Vec<String>,
}

impl Finding {
    pub fn became(&self) -> Became {
        Became::of(self.status)
    }

    /// As one word of an errand's answer.
    pub fn pack(&self) -> String {
        let (active, when) = (u32::from(self.active), self.when.unwrap_or(0));
        let head = format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{when}\u{1f}{active}",
            self.name, self.severity, self.status
        );
        let places = self.places.iter().map(|p| format!("\u{1f}{p}"));
        head + &places.collect::<String>()
    }

    pub fn unpack(s: &str) -> Option<Self> {
        let mut f = s.split('\u{1f}');
        let mut next = || f.next();
        let name = next()?.to_string();
        let severity = next()?.parse().ok()?;
        let status = next()?.parse().ok()?;
        let when: u64 = next()?.parse().ok()?;
        let active = next()? == "1";
        Some(Self {
            name,
            severity,
            status,
            when: (when != 0).then_some(when),
            active,
            places: f.map(String::from).collect(),
        })
    }
}

/// Where Defender says something is ("file:_C:\a.exe"), for people. (Pure; unit tested.)
fn place(resource: &str) -> Option<String> {
    let (kind, at) = resource.split_once(':')?;
    let at = at.trim_start_matches('_');
    match kind {
        "process" => None, // by its number, which says nothing now
        _ => Some(at.to_string()),
    }
}

/// What was found, the newest first. Needs an administrator.
pub fn findings() -> crate::Result<Vec<Finding>> {
    let w = Wmi::connect(NAMESPACE)?;
    let threats = w.query(
        "SELECT * FROM MSFT_MpThreat",
        &["ThreatID", "ThreatName", "SeverityID", "IsActive"],
    )?;
    let seen = w.query(
        "SELECT * FROM MSFT_MpThreatDetection",
        &[
            "ThreatID",
            "ThreatStatusID",
            "InitialDetectionTime",
            "Resources",
        ],
    )?;
    let mut v: Vec<Finding> = seen
        .iter()
        .map(|d| {
            let id = d[0].number();
            let of = threats.iter().find(|t| t[0].number() == id);
            let number = |v: &Value| v.number().unwrap_or(0.0) as u32;
            let status = number(&d[1]);
            let mut places: Vec<String> = d[3].list().iter().filter_map(|r| place(r)).collect();
            places.dedup();
            Finding {
                name: of.map_or_else(|| "Something harmful".into(), |t| text(&t[1])),
                severity: of.map_or(0, |t| number(&t[2])),
                // Detections of old are done with, even when there is a new one.
                active: of.is_some_and(|t| t[3].yes() == Some(true))
                    && matches!(Became::of(status), Became::Found | Became::Failed),
                status,
                when: time(&d[2]),
                places,
            }
        })
        .collect();
    v.sort_by_key(|f| std::cmp::Reverse(f.when));
    Ok(v)
}

/// Something that was put away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quarantined {
    pub name: String,
    pub place: String,
    /// As Defender says it.
    pub when: String,
}

/// What `MpCmdRun -Restore -ListAll` says. (Pure; unit tested.)
fn listed(said: &str) -> Vec<Quarantined> {
    let mut name = "";
    let mut v: Vec<Quarantined> = Vec::new();
    for line in said.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("ThreatName = ") {
            name = n.trim();
        } else if let Some((at, when)) = line.rsplit_once(" quarantined at ")
            && let Some(file) = at.strip_prefix("file:")
            && !name.is_empty()
        {
            v.push(Quarantined {
                name: name.into(),
                place: file.trim_start_matches('_').into(),
                when: when.into(),
            });
        }
    }
    v
}

/// Defender's command line tool, where it is.
pub fn tool() -> Option<PathBuf> {
    let dir = crate::files::known_folder(crate::files::Known::ProgramFiles)?;
    let p = PathBuf::from(dir).join(r"Windows Defender\MpCmdRun.exe");
    p.is_file().then_some(p)
}

/// Runs the tool: its exit code and what it says.
fn ask(args: &[&str]) -> Result<(u32, String), String> {
    let tool = tool().ok_or("Microsoft Defender is not on this PC")?;
    elevated::says(&tool.to_string_lossy(), args).map_err(|e| e.to_string())
}

/// The files that were put away. Needs an administrator.
pub fn quarantine() -> Result<Vec<Quarantined>, String> {
    match ask(&["-Restore", "-ListAll"])? {
        (0, said) => Ok(listed(&said)),
        (n, _) => Err(format!("The quarantine can't be read (error {n:#x})")),
    }
}

/// Puts a file back where it was. Needs an administrator.
pub fn restore(q: &Quarantined) -> Result<(), String> {
    let lossy = q.place.contains('\u{fffd}');
    let (how, what) = match q.place.is_empty() || lossy {
        true => ("-Name", &q.name),
        false => ("-FilePath", &q.place),
    };
    if what.starts_with('-') || what.contains(['"', '\n']) {
        return Err("It has a name that can't be used".into());
    }
    match ask(&["-Restore", how, what])? {
        (0, _) => Ok(()),
        (n, _) => Err(format!("It was not put back (error {n:#x})")),
    }
}

/// Removes everything harmful that is still there. Needs an administrator.
pub fn remove_found() -> crate::Result<()> {
    Wmi::connect(NAMESPACE)?
        .call("MSFT_MpThreat", "MSFT_MpThreat", "Remove", &[])
        .and_then(Answer::ok)
        .map(drop)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scan {
    Quick,
    Full,
    /// A file or folder.
    Of(String),
}

/// How a scan ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scanned {
    /// Nothing, or nothing that is still there.
    Clean,
    /// Something is there, or it was stopped, or went wrong.
    Trouble,
}

/// Looks for what is harmful, for minutes or hours. Defender tells no progress.
pub fn scan(s: &Scan) -> Result<Scanned, String> {
    let (code, _) = match s {
        Scan::Quick => ask(&["-Scan", "-ScanType", "1"])?,
        Scan::Full => ask(&["-Scan", "-ScanType", "2"])?,
        Scan::Of(path) => ask(&["-Scan", "-ScanType", "3", "-File", path])?,
    };
    match code {
        0 => Ok(Scanned::Clean),
        2 => Ok(Scanned::Trouble),
        n => Err(format!("The scan didn't start (error {n:#x})")),
    }
}

/// Stops the scan that runs.
pub fn stop_scan() -> Result<(), String> {
    match ask(&["-Scan", "-Cancel"])? {
        (0, _) => Ok(()),
        (n, _) => Err(format!("It can't be stopped (error {n:#x})")),
    }
}

/// Gets what Defender knows harmful things by.
pub fn update() -> Result<(), String> {
    match ask(&["-SignatureUpdate"])? {
        (0, _) => Ok(()),
        (n, _) => Err(format!("It didn't work (error {n:#x})")),
    }
}

/// Restarts the PC and scans it before Windows starts. Needs an administrator.
pub fn scan_offline() -> crate::Result<()> {
    Wmi::connect(NAMESPACE)?
        .call("MSFT_MpWDOScan", "MSFT_MpWDOScan", "Start", &[])
        .and_then(Answer::ok)
        .map(drop)
}

/// The folders ransomware protection guards besides Windows' usual ones, and the programs it
/// lets change them; an error when only an administrator may know. Blocks, with COM.
/// <https://learn.microsoft.com/en-us/defender-endpoint/customize-controlled-folders>
pub fn guarded() -> crate::Result<Vec<Exclusion>> {
    let kinds = [Left::Guarded, Left::Trusted];
    let names = kinds.map(Left::name);
    let rows = Wmi::connect(NAMESPACE)?.query("SELECT * FROM MSFT_MpPreference", &names)?;
    let row = rows.first().ok_or_else(crate::Error::empty)?;
    let mut out = Vec::new();
    for (kind, v) in kinds.into_iter().zip(row) {
        for what in v.list() {
            if what.starts_with("N/A:") {
                return Err(crate::Error::empty());
            }
            out.push(Exclusion {
                kind,
                what: what.clone(),
            });
        }
    }
    Ok(out)
}

/// Leaves something out of scans, or no longer. Needs an administrator.
pub fn exclude(e: &Exclusion, yes: bool) -> crate::Result<()> {
    let what = [e.what.as_str()];
    let method = if yes { "Add" } else { "Remove" };
    Wmi::connect(NAMESPACE)?
        .call(
            "MSFT_MpPreference",
            "MSFT_MpPreference",
            method,
            &[(e.kind.name(), Arg::Texts(&what))],
        )
        .and_then(Answer::ok)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        // 1 January 1970, 00:00 UTC.
        let epoch = 116_444_736_000_000_000u64;
        assert_eq!(cim_time("19700101000000.000000+000"), Some(epoch));
        assert_eq!(cim_time("19700101013000.000000+090"), Some(epoch));
        assert_eq!(cim_time("19691231190000.000000-300"), Some(epoch));
        for bad in ["", "16010101000000.000000+000", "nonsense"] {
            assert_eq!(cim_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_the_quarantine() {
        let said = "The following items are quarantined:\r\n\r\nThreatName = Virus:DOS/Made_Up\r\n      \
                    startup:C:\\Users\\Anna\\a.lnk quarantined at 1/2/2026 6:58:40 PM (UTC)\r\n      \
                    file:C:\\a quarantined at b\\x.exe quarantined at 1/2/2026 6:58:40 PM (UTC)\r\n\r\n\
                    ThreatName = Tool:Win32/Other\r\n      file:_D:\\y.zip quarantined at 3/4/2026 1:00:00 AM (UTC)\r\n";
        let v = listed(said);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].place, r"C:\a quarantined at b\x.exe");
        assert_eq!(
            (v[1].name.as_str(), v[1].place.as_str()),
            ("Tool:Win32/Other", r"D:\y.zip")
        );
        assert_eq!(v[1].when, "3/4/2026 1:00:00 AM (UTC)");
        assert!(listed("No quarantined items").is_empty());
    }

    #[test]
    fn findings_travel() {
        let f = Finding {
            name: "Tool:Win32/Made_Up".into(),
            severity: 4,
            status: 103,
            when: Some(5),
            active: true,
            places: vec![r"C:\a b.exe".into(), r"C:\c".into()],
        };
        assert_eq!(Finding::unpack(&f.pack()), Some(f.clone()));
        assert_eq!(f.became(), Became::Failed);
        assert_eq!(Finding::unpack("x"), None);
        assert_eq!(place(r"file:_C:\a.exe").as_deref(), Some(r"C:\a.exe"));
        assert_eq!(place("process:_pid:3"), None);
    }

    #[test]
    fn wide_exclusions() {
        let e = |kind, what: &str| Exclusion {
            kind,
            what: what.into(),
        };
        for what in [r"G:\", r"C:\*", "c:\\windows\\", "D:"] {
            assert!(e(Left::Path, what).is_wide(), "{what}");
        }
        assert!(!e(Left::Path, r"C:\Games").is_wide());
        assert!(!e(Left::Extension, "c").is_wide());
        assert_eq!(Left::named("ExclusionPath"), Some(Left::Path));
    }

    /// Reads only; names are not printed.
    #[test]
    #[ignore = "reads this machine's antivirus"]
    fn reads_the_antivirus() {
        let _com = crate::com::init_mta().unwrap();
        println!("{:?}", products());
        let mut s = status().unwrap();
        let n = s.exclusions.take().map(|e| e.len());
        println!("{s:?}, {n:?} exclusions");
        println!("{:?} found", findings().map(|f| f.len()));
        println!("{:?} put away", quarantine().map(|f| f.len()));
    }
}
