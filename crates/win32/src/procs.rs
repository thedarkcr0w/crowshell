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

/// Ends a process immediately, without letting it save (Task Manager's "End task" for a
/// process). Fails with access denied for processes of other users or protected ones.
pub fn terminate(pid: u32) -> crate::Result<()> {
    // SAFETY: the handle is closed below on every path.
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid)? };
    // SAFETY: valid handle with terminate access.
    let r = unsafe { TerminateProcess(h, 1) };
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
        let s = stats(me).unwrap();
        assert!(s.private > 0 && s.working_set > 0);
        assert!(memory().unwrap().total > 0);
        assert!(processor_count() >= 1);
        assert!(system_times().is_some());
    }
}
