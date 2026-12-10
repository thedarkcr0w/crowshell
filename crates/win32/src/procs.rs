//! Processes and system load, for the Tasks app (spec §7).
//!
//! Documented, unprivileged sources only: a Toolhelp snapshot lists processes; per process,
//! `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` gives CPU times and memory counters. That
//! right is refused for protected and some system processes: [`stats`] then returns `None`,
//! which callers show as "access denied", never as zero.
//!
//! Microsoft Learn: `CreateToolhelp32Snapshot`, `Process32FirstW`/`Process32NextW`,
//! `GetProcessTimes`, `GetProcessMemoryInfo`, `GetSystemTimes`, `GlobalMemoryStatusEx`,
//! `GetActiveProcessorCount`, `GetTickCount64`, `TerminateProcess`.

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetProcessTimes, GetSystemTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub parent: u32,
    pub threads: u32,
    /// Executable file name (not the path).
    pub exe: String,
}

/// All processes, from a Toolhelp snapshot.
pub fn snapshot() -> crate::Result<Vec<Entry>> {
    // SAFETY: the snapshot handle is closed below on every path.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? };
    let mut out = Vec::with_capacity(400);
    let mut e = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `e` has dwSize set and outlives each call.
    let mut ok = unsafe { Process32FirstW(snap, &mut e) }.is_ok();
    while ok {
        let len = e
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(e.szExeFile.len());
        out.push(Entry {
            pid: e.th32ProcessID,
            parent: e.th32ParentProcessID,
            threads: e.cntThreads,
            exe: String::from_utf16_lossy(&e.szExeFile[..len]),
        });
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut e) }.is_ok();
    }
    // SAFETY: closes the snapshot opened above.
    let _ = unsafe { CloseHandle(snap) };
    Ok(out)
}

/// The PIDs of all processes: far cheaper than [`snapshot`], to see whether anything started
/// or ended since.
/// <https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-enumprocesses>
pub fn ids() -> crate::Result<Vec<u32>> {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    let mut v = vec![0u32; 1024];
    loop {
        let size = (v.len() * 4) as u32;
        let mut used = 0u32;
        // SAFETY: the buffer holds `size` bytes; the out-pointer outlives the call.
        unsafe { EnumProcesses(v.as_mut_ptr(), size, &mut used)? };
        if used < size {
            v.truncate(used as usize / 4);
            return Ok(v);
        }
        v.resize(v.len() * 2, 0); // full: there may be more
    }
}

fn ft(f: FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Kernel plus user CPU time, in 100 ns units.
    pub cpu_time: u64,
    /// Private commit, bytes.
    pub private: u64,
    pub working_set: u64,
}

/// CPU time and memory of `pid`, or `None` when access is denied or the process is gone.
pub fn stats(pid: u32) -> Option<Stats> {
    // SAFETY: the handle is closed below on every path.
    let h: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let (mut c, mut x, mut k, mut u) = Default::default();
    // SAFETY: four FILETIME out-pointers that outlive the call.
    let times = unsafe { GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) };
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: the EX struct begins with PROCESS_MEMORY_COUNTERS; `cb` names which one it is.
    let mem = unsafe {
        GetProcessMemoryInfo(
            h,
            &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            pmc.cb,
        )
    };
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(h) };
    times.ok()?;
    mem.ok()?;
    Some(Stats {
        cpu_time: ft(k) + ft(u),
        private: pmc.PrivateUsage as u64,
        working_set: pmc.WorkingSetSize as u64,
    })
}

/// System-wide (idle, busy) CPU time in 100 ns units, summed over all processors.
pub fn system_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = Default::default();
    // SAFETY: three FILETIME out-pointers that outlive the call.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    // Kernel time includes idle time.
    let (idle, kernel, user) = (ft(idle), ft(kernel), ft(user));
    Some((idle, (kernel + user).saturating_sub(idle)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

pub fn memory() -> Option<Memory> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `m` has dwLength set and outlives the call.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(Memory {
        total: m.ullTotalPhys,
        available: m.ullAvailPhys,
    })
}

pub fn processor_count() -> u32 {
    // SAFETY: plain value argument.
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1)
}

/// Milliseconds since the system started.
pub fn uptime_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { GetTickCount64() }
}

/// Whether Windows stops with a blue screen when a process ends; `None` when it doesn't say.
/// <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-isprocesscritical>
pub fn critical(pid: u32) -> Option<bool> {
    use windows::Win32::System::Threading::IsProcessCritical;
    let mut yes = windows::core::BOOL(0);
    // SAFETY: the handle is ours and closed once; an out-pointer to a local.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = IsProcessCritical(h, &mut yes);
        let _ = CloseHandle(h);
        r.ok()?;
    }
    Some(yes.as_bool())
}

/// Ends a process immediately, without letting it save (Task Manager's "End task" for a
/// process). Fails with access denied for processes of other users or protected ones, and
/// for those Windows can't go on without.
pub fn terminate(pid: u32) -> crate::Result<()> {
    if critical(pid) == Some(true) {
        return Err(crate::Error::new(
            windows::Win32::Foundation::E_ACCESSDENIED,
            "Windows can't go on without it",
        ));
    }
    // SAFETY: the handle is closed below on every path.
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid)? };
    // SAFETY: valid handle with terminate access.
    let r = unsafe { TerminateProcess(h, 1) };
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(h) };
    r
}

/// Priority classes CrowShell offers. Realtime is deliberately not offered (spec §11: never
/// force realtime priority).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    /// Realtime or an unknown class: shown, never set.
    Other,
}

impl Priority {
    pub const SETTABLE: [Priority; 5] = [
        Priority::Idle,
        Priority::BelowNormal,
        Priority::Normal,
        Priority::AboveNormal,
        Priority::High,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Priority::Idle => "Low",
            Priority::BelowNormal => "Below normal",
            Priority::Normal => "Normal",
            Priority::AboveNormal => "Above normal",
            Priority::High => "High",
            Priority::Other => "Realtime",
        }
    }
}

/// An open handle to a process for repeated limited queries, kept across refreshes so each
/// refresh does not reopen every process. `created` identifies the process instance: a reused
/// PID gets a new `Proc`. Closed on drop.
pub struct Proc {
    handle: HANDLE,
    pub pid: u32,
    /// Creation time (file time); 0 when unknown.
    pub created: u64,
}

impl Drop for Proc {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

impl Proc {
    /// Opens `pid` for limited queries, or `None` when access is denied or it is gone.
    pub fn open(pid: u32) -> Option<Self> {
        // SAFETY: plain values; the handle is owned by the returned value.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut p = Self {
            handle,
            pid,
            created: 0,
        };
        p.created = p.times().map_or(0, |(c, _)| c);
        Some(p)
    }

    /// Full path of its program.
    pub fn image_path(&self) -> Option<String> {
        use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let out = windows::core::PWSTR(buf.as_mut_ptr());
        // SAFETY: owned live handle; `buf` has `len` elements, and on success `len` is the
        // number written.
        unsafe { QueryFullProcessImageNameW(self.handle, PROCESS_NAME_WIN32, out, &mut len) }
            .ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// (creation time, kernel + user CPU time), file time units.
    pub fn times(&self) -> Option<(u64, u64)> {
        let (mut c, mut x, mut k, mut u) = Default::default();
        // SAFETY: four out-pointers that outlive the call; owned live handle.
        unsafe { GetProcessTimes(self.handle, &mut c, &mut x, &mut k, &mut u) }.ok()?;
        Some((ft(c), ft(k) + ft(u)))
    }

    /// (private bytes, working set, peak working set).
    pub fn memory(&self) -> Option<(u64, u64, u64)> {
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: the EX struct begins with PROCESS_MEMORY_COUNTERS; `cb` names which one.
        unsafe {
            GetProcessMemoryInfo(
                self.handle,
                &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                pmc.cb,
            )
        }
        .ok()?;
        Some((
            pmc.PrivateUsage as u64,
            pmc.WorkingSetSize as u64,
            pmc.PeakWorkingSetSize as u64,
        ))
    }

    pub fn handle_count(&self) -> Option<u32> {
        let mut n = 0u32;
        // SAFETY: out-pointer outlives the call.
        unsafe { windows::Win32::System::Threading::GetProcessHandleCount(self.handle, &mut n) }
            .ok()?;
        Some(n)
    }

    /// (bytes read, bytes written, other bytes) since the process started.
    pub fn io(&self) -> Option<(u64, u64, u64)> {
        let mut io = windows::Win32::System::Threading::IO_COUNTERS::default();
        // SAFETY: out-pointer outlives the call.
        unsafe { windows::Win32::System::Threading::GetProcessIoCounters(self.handle, &mut io) }
            .ok()?;
        Some((
            io.ReadTransferCount,
            io.WriteTransferCount,
            io.OtherTransferCount,
        ))
    }

    pub fn priority(&self) -> Option<Priority> {
        use windows::Win32::System::Threading::{
            ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass,
            HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };
        // SAFETY: owned live handle; 0 means failure.
        let c = unsafe { GetPriorityClass(self.handle) };
        Some(match c {
            0 => return None,
            c if c == IDLE_PRIORITY_CLASS.0 => Priority::Idle,
            c if c == BELOW_NORMAL_PRIORITY_CLASS.0 => Priority::BelowNormal,
            c if c == NORMAL_PRIORITY_CLASS.0 => Priority::Normal,
            c if c == ABOVE_NORMAL_PRIORITY_CLASS.0 => Priority::AboveNormal,
            c if c == HIGH_PRIORITY_CLASS.0 => Priority::High,
            _ => Priority::Other,
        })
    }

    /// Whether Efficiency mode (EcoQoS execution-speed throttling) is on; `None` when it
    /// cannot be read (Microsoft Learn: `GetProcessInformation`, `ProcessPowerThrottling`).
    pub fn efficiency(&self) -> Option<bool> {
        use windows::Win32::System::Threading::{
            GetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling,
        };
        let mut s = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ..Default::default()
        };
        // SAFETY: owned live handle; `s` is the documented struct for this class, its size is
        // passed, and it outlives the call.
        unsafe {
            GetProcessInformation(
                self.handle,
                ProcessPowerThrottling,
                &mut s as *mut _ as *mut core::ffi::c_void,
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .ok()?;
        Some(
            s.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
                && s.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0,
        )
    }

    /// "DOMAIN\user" of the process token, or `None` when it cannot be read.
    pub fn user(&self) -> Option<String> {
        use windows::Win32::Security::{
            GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        };
        use windows::Win32::System::Threading::OpenProcessToken;
        let mut token = HANDLE::default();
        // SAFETY: owned live process handle; the token is closed below.
        unsafe { OpenProcessToken(self.handle, TOKEN_QUERY, &mut token) }.ok()?;
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        // SAFETY: `buf` holds 512 bytes, as passed, aligned for TOKEN_USER.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                (buf.len() * 8) as u32,
                &mut len,
            )
        };
        // SAFETY: closes the token opened above.
        let _ = unsafe { CloseHandle(token) };
        ok.ok()?;
        // SAFETY: on success `buf` starts with a TOKEN_USER whose SID points inside `buf`.
        let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
        let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
        let (mut nl, mut dl) = (256u32, 256u32);
        let mut use_ = SID_NAME_USE::default();
        // SAFETY: buffers and their lengths are passed together; `sid` is valid while `buf` is.
        unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(windows::core::PWSTR(name.as_mut_ptr())),
                &mut nl,
                Some(windows::core::PWSTR(domain.as_mut_ptr())),
                &mut dl,
                &mut use_,
            )
        }
        .ok()?;
        let n = String::from_utf16_lossy(&name[..nl as usize]);
        let d = String::from_utf16_lossy(&domain[..dl as usize]);
        Some(if d.is_empty() { n } else { format!("{d}\\{n}") })
    }
}

/// Sets a process's priority class (never realtime).
pub fn set_priority(pid: u32, p: Priority) -> crate::Result<()> {
    use windows::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
        IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_SET_INFORMATION, SetPriorityClass,
    };
    let class = match p {
        Priority::Idle => IDLE_PRIORITY_CLASS,
        Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        Priority::Normal => NORMAL_PRIORITY_CLASS,
        Priority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        Priority::High => HIGH_PRIORITY_CLASS,
        Priority::Other => {
            return Err(crate::Error::new(
                windows::Win32::Foundation::E_INVALIDARG,
                "realtime priority is not offered",
            ));
        }
    };
    // SAFETY: the handle is closed below on every path.
    let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid)? };
    // SAFETY: valid handle with set-information access.
    let r = unsafe { SetPriorityClass(h, class) };
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(h) };
    r
}

/// System-wide memory and object counts (Microsoft Learn: `GetPerformanceInfo`). Sizes in
/// bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Performance {
    /// Committed memory now, and the most that can be committed (RAM plus page files).
    pub commit_total: u64,
    pub commit_limit: u64,
    /// System cache, standby list included (Task Manager's "Cached").
    pub cache: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    pub handles: u32,
    pub processes: u32,
    pub threads: u32,
}

pub fn performance() -> Option<Performance> {
    use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut p = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: `p` outlives the call and its size is passed.
    unsafe { GetPerformanceInfo(&mut p, p.cb) }.ok()?;
    let page = p.PageSize as u64;
    Some(Performance {
        commit_total: p.CommitTotal as u64 * page,
        commit_limit: p.CommitLimit as u64 * page,
        cache: p.SystemCache as u64 * page,
        paged_pool: p.KernelPaged as u64 * page,
        nonpaged_pool: p.KernelNonpaged as u64 * page,
        handles: p.HandleCount,
        processes: p.ProcessCount,
        threads: p.ThreadCount,
    })
}

/// Turns Efficiency mode on or off for a process, as Task Manager does (Microsoft Learn:
/// `SetProcessInformation` with `ProcessPowerThrottling`, and `SetPriorityClass`): on is
/// EcoQoS execution-speed throttling plus idle priority; off releases the throttling to the
/// system's choice and restores normal priority.
pub fn set_efficiency(pid: u32, on: bool) -> crate::Result<()> {
    use windows::Win32::System::Threading::{
        IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        PROCESS_SET_INFORMATION, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        // Off: clear the control bit so the system decides again (documented way to release).
        ControlMask: if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
        StateMask: if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    // SAFETY: the handle is closed below on every path.
    let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid)? };
    // SAFETY: valid handle with set-information access; `state` is the documented struct for
    // this class and outlives the call.
    let r = unsafe {
        SetProcessInformation(
            h,
            ProcessPowerThrottling,
            &state as *const _ as *const core::ffi::c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }
    .and_then(|()| {
        let class = if on {
            IDLE_PRIORITY_CLASS
        } else {
            NORMAL_PRIORITY_CLASS
        };
        // SAFETY: as above.
        unsafe { SetPriorityClass(h, class) }
    });
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(h) };
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_includes_this_process_and_stats_work_for_it() {
        let me = crate::process::current_pid();
        let all = snapshot().unwrap();
        assert!(all.iter().any(|e| e.pid == me));
        assert!(ids().unwrap().contains(&me));
        assert_eq!(critical(me), Some(false));
        let wininit = all
            .iter()
            .find(|e| e.exe.eq_ignore_ascii_case("wininit.exe"));
        assert!(wininit.is_none_or(|e| critical(e.pid) != Some(false)));
        let s = stats(me).unwrap();
        let p = Proc::open(me).unwrap();
        assert!(p.image_path().is_some_and(|i| i.ends_with(".exe")));
        assert!(p.created > 0 && p.handle_count().unwrap() > 0 && p.io().is_some());
        assert_eq!(p.priority(), Some(Priority::Normal));
        assert!(p.user().is_some_and(|u| !u.is_empty()));
        assert!(s.private > 0 && s.working_set > 0);
        assert!(memory().unwrap().total > 0);
        assert!(processor_count() >= 1);
        assert!(system_times().is_some());
        assert!(
            p.efficiency().is_some(),
            "own process answers the throttling query"
        );
        let perf = performance().unwrap();
        assert!(perf.commit_total > 0 && perf.processes > 0 && perf.threads > 0);
    }
}
