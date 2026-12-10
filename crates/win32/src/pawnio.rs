//! PawnIO (<https://pawnio.eu>): a signed, open source kernel driver other programs use to read
//! and set what only a driver can reach. CrowShell does not ship, install or download it:
//! this talks to it when the user has installed it. The driver runs small modules signed by
//! its author; the one used here (`LpcIO`) only reaches the Super I/O chip's ports.
//!
//! The calls are those of `PawnIOLib.h`:
//! <https://github.com/namazso/PawnIO/blob/master/PawnIOLib/include/PawnIOLib.h>; the
//! modules' are in <https://github.com/namazso/PawnIO.Modules>.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createmutexw>

use core::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{HRESULT, PCWSTR};

use crate::nvidia::sym;

type FnOpen = unsafe extern "system" fn(*mut HANDLE) -> HRESULT;
type FnLoad = unsafe extern "system" fn(HANDLE, *const u8, usize) -> HRESULT;
type FnExecute = unsafe extern "system" fn(
    HANDLE,
    *const u8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> HRESULT;
type FnClose = unsafe extern "system" fn(HANDLE) -> HRESULT;

/// Where PawnIO's installer puts it: under Program Files, where only an administrator writes.
fn folder() -> Option<PathBuf> {
    // (As Windows says it: the environment says what any program wrote there.)
    let dir = crate::files::known_folder(crate::files::Known::ProgramFiles)?;
    Some(PathBuf::from(dir).join("PawnIO"))
}

fn library() -> Option<PathBuf> {
    folder()
        .map(|f| f.join("PawnIOLib.dll"))
        .filter(|f| f.is_file())
}

/// The user has installed PawnIO.
pub fn installed() -> bool {
    library().is_some()
}

/// Where a module's file belongs: PawnIO's own folder, where only an administrator writes. A
/// PawnIO that was installed without signature checks runs whatever it is given: no module is
/// taken from where any program could put one.
pub fn module_folder() -> Option<PathBuf> {
    folder()
}

/// A module's file, if it is there.
pub fn module(name: &str) -> Option<PathBuf> {
    module_places(name).into_iter().find(|p| p.is_file())
}

fn module_places(name: &str) -> Vec<PathBuf> {
    let file = format!("{name}.bin");
    folder()
        .map(|f| vec![f.join(&file), f.join("modules").join(&file)])
        .unwrap_or_default()
}

/// A module running in the driver.
pub struct Module {
    lib: HMODULE,
    handle: HANDLE,
    execute: FnExecute,
    close: FnClose,
}

impl Module {
    /// Loads a module's signed code into the driver; the driver refuses what its author did
    /// not sign. Needs an administrator.
    pub fn load(code: &[u8]) -> crate::Result<Self> {
        let path = library().ok_or_else(crate::Error::empty)?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a NUL-terminated full path; what it needs comes from System32 only.
        let lib =
            unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
        // SAFETY: each type matches the declaration of that export in PawnIOLib.h.
        let calls = unsafe {
            (
                sym::<FnOpen>(lib, b"pawnio_open\0"),
                sym::<FnLoad>(lib, b"pawnio_load\0"),
                sym::<FnExecute>(lib, b"pawnio_execute\0"),
                sym::<FnClose>(lib, b"pawnio_close\0"),
            )
        };
        let (Some(open), Some(load), Some(execute), Some(close)) = calls else {
            // SAFETY: the module loaded above, released once.
            let _ = unsafe { FreeLibrary(lib) };
            return Err(crate::Error::empty());
        };
        let mut handle = HANDLE::default();
        // SAFETY: a valid out-pointer.
        if let Err(e) = unsafe { open(&mut handle) }.ok() {
            // SAFETY: as above.
            let _ = unsafe { FreeLibrary(lib) };
            return Err(e);
        }
        // From here on, dropping closes both.
        let module = Self {
            lib,
            handle,
            execute,
            close,
        };
        // SAFETY: a live executor, and a buffer with its length.
        unsafe { load(module.handle, code.as_ptr(), code.len()) }.ok()?;
        Ok(module)
    }

    /// Runs one of the module's functions, whose name ends with a NUL; how many values it
    /// answered with.
    pub fn run(&self, name: &'static str, input: &[u64], out: &mut [u64]) -> crate::Result<usize> {
        assert!(name.ends_with('\0'));
        let mut got = 0;
        // SAFETY: a live executor, a NUL-terminated name, and buffers with their lengths.
        unsafe {
            (self.execute)(
                self.handle,
                name.as_ptr(),
                input.as_ptr(),
                input.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut got,
            )
        }
        .ok()?;
        Ok(got.min(out.len()))
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: both are ours, closed once, the handle first.
        unsafe {
            let _ = (self.close)(self.handle);
            let _ = FreeLibrary(self.lib);
        }
    }
}

// SAFETY: a driver handle may be used from any thread, one at a time (it is not `Sync`).
unsafe impl Send for Module {}

/// The turn at the ISA bus, which programs that read Super I/O chips take one after the
/// other (a convention: every one of them waits for the mutex of this name).
pub struct IsaBus(HANDLE, core::marker::PhantomData<*const c_void>);

impl IsaBus {
    /// Waits for the turn, at most `ms`.
    pub fn take(ms: u32) -> Option<Self> {
        let name = crate::wide(r"Global\Access_ISABUS.HTP.Method");
        // SAFETY: a NUL-terminated name; the handle is closed by drop.
        let h = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.ok()?;
        // SAFETY: a live handle.
        let r = unsafe { WaitForSingleObject(h, ms) };
        if r == WAIT_ABANDONED {
            // The one that had it ended; it is ours now. What it last told the board's
            // firmware to do may not be over yet, and would get between what we do.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            return Some(Self(h, core::marker::PhantomData));
        }
        // SAFETY: ours, closed once.
        let _ = unsafe { CloseHandle(h) };
        None
    }
}

impl Drop for IsaBus {
    fn drop(&mut self) {
        // SAFETY: taken by this thread in `take` (the type is not `Send`), given up and
        // closed once.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_it_nothing_is_loaded() {
        if !installed() {
            assert!(Module::load(&[1, 2, 3]).is_err());
        }
        let places = module_places("LpcIO");
        assert!(places.iter().all(|p| p.ends_with("LpcIO.bin")));
        assert_eq!(places.len(), 2);
    }
}
