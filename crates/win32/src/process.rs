//! Process handles and per-process queries that work without administrator rights.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;

/// An owned kernel handle, closed on drop.
pub struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned exclusively and closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn current_pid() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetCurrentProcessId() }
}

/// Opens a process for limited queries. This right is granted for most processes in the
/// session, but not for protected processes; callers must treat `Err` as "access denied or
/// gone", not as zero (spec §7).
pub fn open_limited(pid: u32) -> crate::Result<OwnedHandle> {
    // SAFETY: no pointers; the returned handle is wrapped immediately.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map(OwnedHandle)
}

/// Full Win32 path of the process image.
pub fn image_path(pid: u32) -> crate::Result<String> {
    let h = open_limited(pid)?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has `len` elements; on success `len` is the number written.
    unsafe {
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)?
    };
    Ok(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Memory counters of the current process, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryInfo {
    /// Private commit ("private bytes"). The spec §11 commit budget.
    pub private_bytes: u64,
    pub working_set: u64,
    pub peak_working_set: u64,
    pub page_faults: u32,
}

pub fn current_memory() -> MemoryInfo {
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: `pmc` is a PROCESS_MEMORY_COUNTERS_EX, which begins with the layout of
    // PROCESS_MEMORY_COUNTERS; `cb` tells the API which one it is. The pseudo-handle from
    // GetCurrentProcess needs no closing.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            pmc.cb,
        )
    };
    if ok.is_err() {
        return MemoryInfo::default();
    }
    MemoryInfo {
        private_bytes: pmc.PrivateUsage as u64,
        working_set: pmc.WorkingSetSize as u64,
        peak_working_set: pmc.PeakWorkingSetSize as u64,
        page_faults: pmc.PageFaultCount,
    }
}
