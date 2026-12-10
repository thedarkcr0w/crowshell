//! Windows services through the Service Control Manager: listing them, and, for an
//! administrator, changing how one starts, stopping and starting it.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-openscmanagerw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-enumservicesstatusexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfigw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfig2w>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-changeserviceconfigw>
//! - <https://learn.microsoft.com/en-us/windows/win32/services/stopping-a-service>
//!
//! Each call asks for no more rights than it needs. Nothing here decides to change a service:
//! that is the user's click (Settings, Background).

use windows::Win32::Foundation::{
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    ENUM_SERVICE_STATUS_PROCESSW, ENUM_SERVICE_STATUSW, ENUM_SERVICE_TYPE, EnumDependentServicesW,
    EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatus, SC_ENUM_PROCESS_INFO, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_AUTO_START,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DEMAND_START,
    SERVICE_DESCRIPTIONW, SERVICE_DISABLED, SERVICE_ENUMERATE_DEPENDENTS, SERVICE_ERROR,
    SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Stopped,
    Starting,
    Stopping,
    Running,
    Resuming,
    Pausing,
    Paused,
    Other(u32),
}

impl State {
    fn from(v: u32) -> Self {
        match v {
            1 => State::Stopped,
            2 => State::Starting,
            3 => State::Stopping,
            4 => State::Running,
            5 => State::Resuming,
            6 => State::Pausing,
            7 => State::Paused,
            n => State::Other(n),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Stopped => "Stopped",
            State::Starting => "Starting",
            State::Stopping => "Stopping",
            State::Running => "Running",
            State::Resuming => "Resuming",
            State::Pausing => "Pausing",
            State::Paused => "Paused",
            State::Other(_) => "Unknown",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartType {
    Boot,
    System,
    Automatic,
    /// Automatic, started shortly after the other automatic services.
    AutomaticDelayed,
    Manual,
    Disabled,
    Other(u32),
}

impl StartType {
    pub fn label(self) -> &'static str {
        match self {
            StartType::Boot => "Boot",
            StartType::System => "System",
            StartType::Automatic => "Automatic",
            StartType::AutomaticDelayed => "Automatic (delayed)",
            StartType::Manual => "Manual",
            StartType::Disabled => "Disabled",
            StartType::Other(_) => "Other",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Service {
    /// The key name (`wuauserv`).
    pub name: String,
    pub display: String,
    pub state: State,
    /// Process id while running, 0 otherwise.
    pub pid: u32,
    /// Shares its process with other services (`svchost.exe -k ...`).
    pub shared: bool,
}

/// Configuration read with `SERVICE_QUERY_CONFIG`; `None` fields were not readable.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub start: Option<StartType>,
    pub binary: Option<String>,
    pub account: Option<String>,
    pub dependencies: Vec<String>,
    pub description: Option<String>,
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenSCManagerW or OpenServiceW and is closed once.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager() -> crate::Result<Handle> {
    // SAFETY: local machine, active database; only connect and enumerate rights.
    let h = unsafe {
        OpenSCManagerW(
            PCWSTR::null(),
            PCWSTR::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        )?
    };
    Ok(Handle(h))
}

fn pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the system returned a NUL-terminated string inside the caller's buffer.
    let s = unsafe { p.to_string() }.ok()?;
    (!s.is_empty()).then_some(s)
}

/// All Win32 services (not drivers) with their state and process.
pub fn list() -> crate::Result<Vec<Service>> {
    let scm = manager()?;
    let mut buf: Vec<u64> = Vec::new();
    let mut resume = 0u32;
    let mut out = Vec::new();
    loop {
        let (mut needed, mut count) = (0u32, 0u32);
        let bytes = buf.len() * 8;
        // SAFETY: the byte view covers `buf` exactly; it is 8-byte aligned as the records need.
        let slice =
            unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), bytes) };
        // SAFETY: all out-pointers are valid locals; the buffer outlives the call.
        let r = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                (bytes > 0).then_some(slice),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        let base = buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
        for i in 0..count as usize {
            // SAFETY: the call wrote `count` records at the start of the buffer.
            let e = unsafe { &*base.add(i) };
            let st = e.ServiceStatusProcess;
            out.push(Service {
                name: pwstr(e.lpServiceName).unwrap_or_default(),
                display: pwstr(e.lpDisplayName).unwrap_or_default(),
                state: State::from(st.dwCurrentState.0),
                pid: st.dwProcessId,
                shared: st.dwServiceType.0 & 0x20 != 0,
            });
        }
        match r {
            Ok(()) => break,
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_MORE_DATA.to_hresult() => {
                // More records than fit: grow to what it asked for and continue from `resume`.
                buf.resize((needed as usize).div_ceil(8).max(buf.len() + 1024), 0);
            }
            Err(e) => return Err(e),
        }
    }
    out.sort_by_cached_key(|s| s.display.to_lowercase());
    Ok(out)
}

/// Reads a service's configuration; fields the caller may not read are `None`.
pub fn config(name: &str) -> crate::Result<Config> {
    let scm = manager()?;
    let w = crate::wide(name);
    // SAFETY: NUL-terminated name; read-only right.
    let svc = Handle(unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), SERVICE_QUERY_CONFIG)? });
    let mut cfg = Config::default();

    let mut needed = 0u32;
    // SAFETY: a size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets
    // `needed`.
    let _ = unsafe { QueryServiceConfigW(svc.0, None, 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let p = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    // SAFETY: the buffer is `needed` bytes, aligned for QUERY_SERVICE_CONFIGW.
    if unsafe { QueryServiceConfigW(svc.0, Some(p), (buf.len() * 8) as u32, &mut needed) }.is_ok() {
        // SAFETY: filled by the call above.
        let q = unsafe { &*p };
        let delayed = q.dwStartType.0 == 2 && delayed_auto_start(&svc);
        cfg.start = Some(match q.dwStartType.0 {
            0 => StartType::Boot,
            1 => StartType::System,
            2 if delayed => StartType::AutomaticDelayed,
            2 => StartType::Automatic,
            3 => StartType::Manual,
            4 => StartType::Disabled,
            n => StartType::Other(n),
        });
        cfg.binary = pwstr(q.lpBinaryPathName);
        cfg.account = pwstr(q.lpServiceStartName);
        cfg.dependencies = multi_sz(q.lpDependencies);
    }
    cfg.description = config2(&svc, SERVICE_CONFIG_DESCRIPTION.0).and_then(|b| {
        // SAFETY: the buffer holds a SERVICE_DESCRIPTIONW with pointers into itself.
        let d = unsafe { &*b.as_ptr().cast::<SERVICE_DESCRIPTIONW>() };
        pwstr(d.lpDescription)
    });
    Ok(cfg)
}

fn open(name: &str, rights: u32) -> crate::Result<Handle> {
    let scm = manager()?;
    let w = crate::wide(name);
    // SAFETY: a NUL-terminated name; the handle is owned by the returned value.
    let h = unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), rights)? };
    Ok(Handle(h))
}

/// Changes how a service starts ([`StartType::Automatic`], [`StartType::AutomaticDelayed`],
/// [`StartType::Manual`] or [`StartType::Disabled`]).
pub fn set_start(name: &str, start: StartType) -> crate::Result<()> {
    let kind = match start {
        StartType::Automatic | StartType::AutomaticDelayed => SERVICE_AUTO_START,
        StartType::Manual => SERVICE_DEMAND_START,
        StartType::Disabled => SERVICE_DISABLED,
        _ => return Err(windows::Win32::Foundation::E_INVALIDARG.into()),
    };
    // Changing the configuration to automatic may ask for the right to start it.
    let svc = open(name, SERVICE_CHANGE_CONFIG | SERVICE_START).or_else(|e| match start {
        StartType::Disabled => open(name, SERVICE_CHANGE_CONFIG),
        _ => Err(e),
    })?;
    let null = PCWSTR::null;
    // SAFETY: everything but the start type is "no change" (SERVICE_NO_CHANGE, null).
    unsafe {
        ChangeServiceConfigW(
            svc.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            kind,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            null(),
            null(),
            None,
            null(),
            null(),
            null(),
            null(),
        )?;
    }
    if kind == SERVICE_AUTO_START {
        let info = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: (start == StartType::AutomaticDelayed).into(),
        };
        // SAFETY: the structure this level takes; it outlives the call.
        unsafe {
            ChangeServiceConfig2W(
                svc.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some((&info as *const SERVICE_DELAYED_AUTO_START_INFO).cast()),
            )?;
        }
    }
    Ok(())
}

/// Starts a service that is not running. Returns before it is up.
pub fn start(name: &str) -> crate::Result<()> {
    let svc = open(name, SERVICE_START)?;
    // SAFETY: a live handle with the right to start; no arguments.
    match unsafe { StartServiceW(svc.0, None) } {
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
        r => r,
    }
}

/// The running services that need this one: they would stop with it.
pub fn needed_by(name: &str) -> Vec<String> {
    open(name, SERVICE_ENUMERATE_DEPENDENTS)
        .and_then(|s| dependents(&s))
        .unwrap_or_default()
}

/// How long [`stop`] waits for a service.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Stops a service, and the running ones that need it first, and waits until they have
/// (worker threads only).
pub fn stop(name: &str) -> crate::Result<()> {
    let svc = open(
        name,
        SERVICE_STOP | SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS,
    )?;
    for d in dependents(&svc)? {
        stop_one(&open(&d, SERVICE_STOP | SERVICE_QUERY_STATUS)?)?;
    }
    stop_one(&svc)
}

/// Stops a service and starts it again, with those that had to stop for it (worker threads
/// only). It is started also when it would not stop in time: it may have done so since.
pub fn restart(name: &str) -> crate::Result<()> {
    let others = needed_by(name);
    let stopped = stop(name);
    let started = start(name);
    for o in others.iter().rev() {
        let _ = start(o);
    }
    stopped.and(started)
}

fn stop_one(svc: &Handle) -> crate::Result<()> {
    let mut st = SERVICE_STATUS::default();
    // SAFETY: a live handle with the right to stop; `st` outlives the calls.
    match unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) } {
        Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => return Ok(()),
        // Already on its way.
        Err(e) if e.code() != ERROR_SERVICE_CANNOT_ACCEPT_CTRL.to_hresult() => return Err(e),
        _ => {}
    }
    let began = std::time::Instant::now();
    loop {
        // SAFETY: as above, with the right to query.
        unsafe { QueryServiceStatus(svc.0, &mut st)? };
        if st.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if began.elapsed() > STOP_WAIT {
            return Err(windows::Win32::Foundation::ERROR_TIMEOUT
                .to_hresult()
                .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// The running services that need this one, in the order they can be stopped.
fn dependents(svc: &Handle) -> crate::Result<Vec<String>> {
    let (mut need, mut n) = (0u32, 0u32);
    // SAFETY: a size query with no buffer.
    let r = unsafe { EnumDependentServicesW(svc.0, SERVICE_ACTIVE, None, 0, &mut need, &mut n) };
    if need == 0 {
        return r.map(|()| Vec::new());
    }
    let mut buf = vec![0u64; (need as usize).div_ceil(8)];
    let p = buf.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>();
    let bytes = (buf.len() * 8) as u32;
    // SAFETY: the buffer is as large as asked for and aligned for the records; their strings
    // are inside it.
    unsafe {
        EnumDependentServicesW(svc.0, SERVICE_ACTIVE, Some(p), bytes, &mut need, &mut n)?;
        let list = core::slice::from_raw_parts(p, n as usize);
        Ok(list.iter().filter_map(|s| pwstr(s.lpServiceName)).collect())
    }
}

fn delayed_auto_start(svc: &Handle) -> bool {
    config2(svc, SERVICE_CONFIG_DELAYED_AUTO_START_INFO.0).is_some_and(|b| {
        // SAFETY: the buffer holds a SERVICE_DELAYED_AUTO_START_INFO.
        unsafe {
            (*b.as_ptr().cast::<SERVICE_DELAYED_AUTO_START_INFO>())
                .fDelayedAutostart
                .as_bool()
        }
    })
}

/// `QueryServiceConfig2W` into an 8-byte aligned buffer.
fn config2(svc: &Handle, level: u32) -> Option<Vec<u64>> {
    use windows::Win32::System::Services::SERVICE_CONFIG;
    let mut needed = 0u32;
    // SAFETY: a size query with no buffer.
    let _ = unsafe { QueryServiceConfig2W(svc.0, SERVICE_CONFIG(level), None, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    let bytes = buf.len() * 8;
    // SAFETY: the byte view covers `buf` exactly.
    let slice = unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), bytes) };
    // SAFETY: the buffer is large enough per the size query.
    unsafe { QueryServiceConfig2W(svc.0, SERVICE_CONFIG(level), Some(slice), &mut needed) }
        .ok()
        .map(|_| buf)
}

/// A REG_MULTI_SZ-style list: strings separated by NULs, ended by an empty string.
fn multi_sz(p: PWSTR) -> Vec<String> {
    let mut out = Vec::new();
    if p.is_null() {
        return out;
    }
    let mut cur = p.0;
    loop {
        let mut n = 0;
        // SAFETY: each item is NUL-terminated and the list ends with an empty item, all
        // inside the configuration buffer.
        while unsafe { *cur.add(n) } != 0 {
            n += 1;
        }
        if n == 0 {
            break;
        }
        // SAFETY: `n` units were just read from this item.
        let item = unsafe { core::slice::from_raw_parts(cur, n) };
        out.push(
            String::from_utf16_lossy(item)
                .trim_start_matches('+')
                .to_string(),
        );
        // SAFETY: skips the item and its NUL, staying inside the list.
        cur = unsafe { cur.add(n + 1) };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_services_and_reads_a_config() {
        let all = list().unwrap();
        assert!(all.len() > 50, "{}", all.len());
        let rpc = all
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("RpcSs"))
            .unwrap();
        assert_eq!(rpc.state, State::Running);
        assert!(rpc.pid != 0);
        let c = config("RpcSs").unwrap();
        assert_eq!(c.start, Some(StartType::Automatic));
        assert!(c.binary.unwrap().to_lowercase().contains("svchost"));
        // What needs RPC, which is nearly everything; only read.
        let svc = open("RpcSs", SERVICE_ENUMERATE_DEPENDENTS).unwrap();
        assert!(dependents(&svc).unwrap().len() > 10);
    }
}
