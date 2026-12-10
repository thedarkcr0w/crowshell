//! Process handles and per-process queries that work without administrator rights.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{PCWSTR, PWSTR};

/// An owned kernel handle, closed on drop.
pub struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned exclusively and closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Ends this process at once. Windows' orderly exit stops every other thread and then asks
/// each DLL to clean up, and some of Windows' own (WinRT, app launching) wait there for a
/// thread that is gone: a closed app would stay in the process list for good. Only after
/// everything worth keeping is saved.
pub fn exit_now(code: u32) -> ! {
    // SAFETY: no pointers; does not return.
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(GetCurrentProcess(), code);
    }
    std::process::abort()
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

/// Has the heaps give memory back to Windows that they keep for later.
/// <https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsetinformation>
pub fn trim_heaps() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: its version (1) and no flags.
    let info = [1u32, 0];
    // SAFETY: `info` has the layout the class asks for and outlives the call; no heap means
    // all of this process'.
    let _ = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(info.as_ptr().cast()),
            size_of_val(&info),
        )
    };
}

/// Milliseconds since this process was created, for measuring how long it takes to show its
/// first frame.
/// <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes>
/// <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemtimepreciseasfiletime>
pub fn age_ms() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows::Win32::System::Threading::GetProcessTimes;
    let (mut created, mut x, mut k, mut u) = Default::default();
    // SAFETY: four out-pointers that outlive the call; the pseudo-handle needs no closing.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut x, &mut k, &mut u) }
        .is_err()
    {
        return 0.0;
    }
    // SAFETY: no arguments.
    let now = unsafe { GetSystemTimePreciseAsFileTime() };
    let t = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    t(now).saturating_sub(t(created)) as f64 / 1e4
}

/// When a process began (a `FILETIME`), which tells it from a later one with the same number.
/// `None` when it is gone or may not be asked.
pub fn started(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;
    let h = open_limited(pid).ok()?;
    let (mut created, mut x, mut k, mut u) = Default::default();
    // SAFETY: a live handle and four out-pointers that outlive the call.
    unsafe { GetProcessTimes(h.0, &mut created, &mut x, &mut k, &mut u) }.ok()?;
    let t: FILETIME = created;
    Some((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64)
}

/// The "FileDescription" of an executable's version resource, which is the name apps are
/// shown under (for example "Google Chrome"). `None` when the file has no version resource.
pub fn file_description(path: &str) -> Option<String> {
    let [d] = version_strings(path, ["FileDescription"]);
    d
}

/// [`file_description`] and [`file_company`], reading the file once.
pub fn file_names(path: &str) -> (Option<String>, Option<String>) {
    let [d, c] = version_strings(path, ["FileDescription", "CompanyName"]);
    (d, c)
}

/// The "CompanyName" of an executable's version resource (Task Manager's "Publisher").
pub fn file_company(path: &str) -> Option<String> {
    let [c] = version_strings(path, ["CompanyName"]);
    c
}

/// Strings from the first string table of a file's version resource (Microsoft Learn:
/// `GetFileVersionInfoW`, `VerQueryValueW`).
fn version_strings<const N: usize>(path: &str, fields: [&str; N]) -> [Option<String>; N] {
    read_version_strings(path, fields).unwrap_or([const { None }; N])
}

fn read_version_strings<const N: usize>(
    path: &str,
    fields: [&str; N],
) -> Option<[Option<String>; N]> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::core::PCWSTR;

    let wpath = crate::wide(path);
    // SAFETY: the path is NUL-terminated; no handle is requested.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), None) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    // SAFETY: `block` has exactly `size` bytes, as passed.
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(wpath.as_ptr()),
            None,
            size,
            block.as_mut_ptr().cast(),
        )
    }
    .ok()?;

    let query = |sub: &str| -> Option<(*const u8, u32)> {
        let sub = crate::wide(sub);
        let mut ptr = core::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: `block` holds the version resource read above; on success `ptr` points
        // inside `block` and `len` counts the value's units.
        let ok = unsafe {
            VerQueryValueW(
                block.as_ptr().cast(),
                PCWSTR(sub.as_ptr()),
                &mut ptr,
                &mut len,
            )
        };
        (ok.as_bool() && !ptr.is_null() && len > 0).then_some((ptr as *const u8, len))
    };

    // The first language/code page pair names the string table to read.
    let (ptr, len) = query("\\VarFileInfo\\Translation")?;
    if len < 4 {
        return None;
    }
    // SAFETY: the translation value is at least 4 bytes inside `block` (checked above); read
    // unaligned because resource data has no alignment guarantee.
    let (lang, cp) = unsafe {
        (
            core::ptr::read_unaligned(ptr as *const u16),
            core::ptr::read_unaligned(ptr.add(2) as *const u16),
        )
    };
    Some(fields.map(|field| {
        let (ptr, len) = query(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"))?;
        // SAFETY: string values are `len` UTF-16 units (with the terminator) inside `block`.
        let units = unsafe { core::slice::from_raw_parts(ptr as *const u16, len as usize) };
        let s = String::from_utf16_lossy(units);
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }))
}

/// Held by the one process that may do something; released when dropped (or when the process
/// ends).
pub struct Only(windows::Win32::Foundation::HANDLE);

impl Only {
    /// Becomes the one called `name` in this session, waiting at most `ms` for another to end.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createmutexw>
    pub fn one(name: &str, ms: u32) -> Option<Self> {
        use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let w = crate::wide(name);
        // SAFETY: NUL-terminated name; the handle is ours (closed by drop).
        let only = Self(unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }.ok()?);
        // SAFETY: a live handle.
        let r = unsafe { WaitForSingleObject(only.0, ms) };
        // Abandoned: the other one ended without letting go; it is ours now.
        (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then_some(only)
    }
}

impl Drop for Only {
    fn drop(&mut self) {
        // SAFETY: lets go of the mutex, which the thread that took it does here (not taken,
        // this fails and does nothing), and closes the handle opened in `one`, once.
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
