//! Per-process facts beyond `crate::procs`: window-manager objects, I/O counts, page faults,
//! elevation, architecture, package, affinity, and loaded modules. `None` is "denied or
//! gone", never zero.
//!
//! Microsoft Learn: `GetGuiResources`, `GetProcessIoCounters`, `GetProcessMemoryInfo`,
//! `GetTokenInformation` (`TokenElevation`), `IsWow64Process2`, `GetPackageFullName`,
//! `GetProcessAffinityMask`, `ProcessIdToSessionId`, `CreateToolhelp32Snapshot`
//! (`TH32CS_SNAPMODULE`).

use windows::Win32::Foundation::{CloseHandle, ERROR_BAD_LENGTH, ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::Packaging::Appx::GetPackageFullName;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::IMAGE_FILE_MACHINE;
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetGuiResources, GetProcessAffinityMask, GetProcessIoCounters,
    IO_COUNTERS, IsWow64Process2, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// A process opened for limited queries, closed on drop.
pub struct Query(HANDLE);

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Counts that change while the process runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    /// GDI and USER objects; `None` when not readable (zero is a real answer: no windows).
    pub gdi: Option<u32>,
    pub user: Option<u32>,
    /// Read, write and other operations since the process started.
    pub io_ops: Option<u64>,
    pub page_faults: Option<u32>,
}

/// What stays the same for the life of a process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fixed {
    pub elevated: Option<bool>,
    /// "x64", "x86", "Arm64".
    pub arch: Option<&'static str>,
    /// The package it belongs to, when it is a packaged app.
    pub package: Option<String>,
    pub session: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    pub path: String,
    pub size: u32,
}

impl Query {
    pub fn open(pid: u32) -> Option<Self> {
        // SAFETY: plain values; the handle is owned by the returned value.
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .ok()
            .map(Self)
    }

    pub fn counts(&self) -> Counts {
        // SAFETY: a live process handle.
        let gui = |k| unsafe { GetGuiResources(self.0, k) };
        let mut io = IO_COUNTERS::default();
        // SAFETY: an out-pointer that outlives the call.
        let io_ok = unsafe { GetProcessIoCounters(self.0, &mut io) }.is_ok();
        let mut m = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: the struct and its size are passed together.
        let m_ok = unsafe { GetProcessMemoryInfo(self.0, &mut m, m.cb) }.is_ok();
        Counts {
            gdi: Some(gui(GR_GDIOBJECTS)),
            user: Some(gui(GR_USEROBJECTS)),
            io_ops: io_ok
                .then(|| io.ReadOperationCount + io.WriteOperationCount + io.OtherOperationCount),
            page_faults: m_ok.then_some(m.PageFaultCount),
        }
    }

    /// The processors it may run on, as a bit mask of its group.
    pub fn affinity(&self) -> Option<usize> {
        let (mut p, mut s) = (0usize, 0usize);
        // SAFETY: two out-pointers that outlive the call.
        unsafe { GetProcessAffinityMask(self.0, &mut p, &mut s) }.ok()?;
        (p != 0).then_some(p)
    }

    pub fn fixed(&self, pid: u32) -> Fixed {
        let mut session = 0u32;
        // SAFETY: an out-pointer that outlives the call.
        let session_ok = unsafe { ProcessIdToSessionId(pid, &mut session) }.is_ok();
        Fixed {
            elevated: self.elevated(),
            arch: self.arch(),
            package: self.package(),
            session: session_ok.then_some(session),
        }
    }

    fn elevated(&self) -> Option<bool> {
        let mut token = HANDLE::default();
        // SAFETY: a live process handle; the token is closed below.
        unsafe { OpenProcessToken(self.0, TOKEN_QUERY, &mut token) }.ok()?;
        let (mut v, mut len) = (0u32, 0u32);
        // SAFETY: TOKEN_ELEVATION is one u32, passed with its size.
        let r = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut v).cast()),
                4,
                &mut len,
            )
        };
        // SAFETY: closes the token opened above.
        let _ = unsafe { CloseHandle(token) };
        r.ok()?;
        Some(v != 0)
    }

    fn arch(&self) -> Option<&'static str> {
        let (mut p, mut n) = (IMAGE_FILE_MACHINE::default(), IMAGE_FILE_MACHINE::default());
        // SAFETY: two out-pointers that outlive the call.
        unsafe { IsWow64Process2(self.0, &mut p, Some(&mut n)) }.ok()?;
        // IMAGE_FILE_MACHINE_UNKNOWN: the process runs as the PC's own kind.
        Some(match if p.0 == 0 { n.0 } else { p.0 } {
            0x8664 => "x64",
            0x014C => "x86",
            0xAA64 => "Arm64",
            0x01C4 => "Arm",
            _ => "other",
        })
    }

    fn package(&self) -> Option<String> {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: a buffer with its length; fails with "no package" for ordinary programs.
        let r = unsafe {
            GetPackageFullName(
                self.0,
                &mut len,
                Some(windows::core::PWSTR(buf.as_mut_ptr())),
            )
        };
        (r == ERROR_SUCCESS && len > 1)
            .then(|| String::from_utf16_lossy(&buf[..(len as usize - 1).min(buf.len())]))
    }
}

/// The programs and libraries loaded into a process, in load order.
pub fn modules(pid: u32) -> crate::Result<Vec<Module>> {
    let text = |u: &[u16]| {
        let n = u.iter().position(|&c| c == 0).unwrap_or(u.len());
        String::from_utf16_lossy(&u[..n])
    };
    // SAFETY: the snapshot is closed below.
    let take = || unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
    // A process that loads a library meanwhile: to be asked again, as documented.
    // <https://learn.microsoft.com/en-us/windows/win32/api/tlhelp32/nf-tlhelp32-createtoolhelp32snapshot>
    let busy = |e: &crate::Error| e.code() == ERROR_BAD_LENGTH.to_hresult();
    let mut snap = take();
    for _ in 0..20 {
        if !snap.as_ref().is_err_and(busy) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        snap = take();
    }
    let snap = snap?;
    let mut e = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: `e` has its size set and outlives each call.
    let mut ok = unsafe { Module32FirstW(snap, &mut e) }.is_ok();
    while ok {
        out.push(Module {
            name: text(&e.szModule),
            path: text(&e.szExePath),
            size: e.modBaseSize,
        });
        // SAFETY: as above.
        ok = unsafe { Module32NextW(snap, &mut e) }.is_ok();
    }
    // SAFETY: closes the snapshot opened above.
    let _ = unsafe { CloseHandle(snap) };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_process() {
        let me = std::process::id();
        let q = Query::open(me).unwrap();
        let f = q.fixed(me);
        assert!(f.elevated.is_some() && f.arch.is_some() && f.session.is_some());
        assert_eq!(f.package, None);
        let c = q.counts();
        assert!(c.page_faults.is_some_and(|n| n > 0) && c.io_ops.is_some());
        assert!(q.affinity().is_some());
        let m = modules(me).unwrap();
        assert!(m.iter().any(|m| m.name.eq_ignore_ascii_case("ntdll.dll")));
        assert!(Query::open(u32::MAX).is_none());
    }
}
