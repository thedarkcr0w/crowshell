//! Windows' optional features and capabilities, through the DISM API: what there is, and
//! turning it on and off. Administrators only, and slow: in an elevated helper.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dism/dism-api-reference>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dism/dismopensession-function>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dism/dismenablefeature-function>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dism/dismgetcapabilities>
//!
//! The functions come with Windows but not with its SDK: they are looked up in System32's
//! `dismapi.dll` and declared here as documented.

use core::ffi::c_void;

use windows::Win32::Foundation::{ERROR_SUCCESS_REBOOT_REQUIRED, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{BOOL, HRESULT, PCSTR, PCWSTR, s, w};

/// `DismPackageFeatureState`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    On,
    /// It will be once Windows has restarted.
    OnSoon,
    OffSoon,
}

impl State {
    fn of(v: i32) -> Self {
        match v {
            1 => State::OffSoon,
            4 | 7 => State::On,
            5 => State::OnSoon,
            _ => State::Off,
        }
    }

    pub fn is_on(self) -> bool {
        matches!(self, State::On | State::OnSoon)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Named {
    pub name: String,
    pub state: State,
}

/// Microsoft's name for the Windows that runs.
const ONLINE: PCWSTR = w!("DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}");

/// `DismFeature` and `DismCapability`, which look alike; dismapi.h packs its structures.
#[repr(C, packed)]
struct RawNamed {
    name: PCWSTR,
    state: i32,
}

type Progress = unsafe extern "system" fn(u32, u32, *mut c_void);
type Initialize = unsafe extern "system" fn(i32, PCWSTR, PCWSTR) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type OpenSession = unsafe extern "system" fn(PCWSTR, PCWSTR, PCWSTR, *mut u32) -> HRESULT;
type CloseSession = unsafe extern "system" fn(u32) -> HRESULT;
type Delete = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type GetFeatures =
    unsafe extern "system" fn(u32, PCWSTR, i32, *mut *mut RawNamed, *mut u32) -> HRESULT;
type GetCapabilities = unsafe extern "system" fn(u32, *mut *mut RawNamed, *mut u32) -> HRESULT;
type EnableFeature = unsafe extern "system" fn(
    u32,
    PCWSTR,
    PCWSTR,
    i32,
    BOOL,
    *const PCWSTR,
    u32,
    BOOL,
    *mut c_void,
    Option<Progress>,
    *mut c_void,
) -> HRESULT;
type DisableFeature = unsafe extern "system" fn(
    u32,
    PCWSTR,
    PCWSTR,
    BOOL,
    *mut c_void,
    Option<Progress>,
    *mut c_void,
) -> HRESULT;
type AddCapability = unsafe extern "system" fn(
    u32,
    PCWSTR,
    BOOL,
    *const PCWSTR,
    u32,
    *mut c_void,
    Option<Progress>,
    *mut c_void,
) -> HRESULT;
type RemoveCapability =
    unsafe extern "system" fn(u32, PCWSTR, *mut c_void, Option<Progress>, *mut c_void) -> HRESULT;

/// DISM at work on the Windows that runs.
pub struct Session {
    lib: HMODULE,
    id: u32,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the session and the library are ours; each is let go of once.
        unsafe {
            if let Ok(f) = self.function::<CloseSession>(s!("DismCloseSession")) {
                let _ = f(self.id);
            }
            if let Ok(f) = self.function::<Shutdown>(s!("DismShutdown")) {
                let _ = f();
            }
            let _ = FreeLibrary(self.lib);
        }
    }
}

/// Tells the closure behind `user` how far it is, percent.
unsafe extern "system" fn progress(current: u32, total: u32, user: *mut c_void) {
    // SAFETY: `user` is the closure given to `set_feature` or `set_capability`, which
    // outlives the call that this is called during.
    let f = unsafe { &mut *user.cast::<&mut dyn FnMut(u32)>() };
    f((current as u64 * 100 / total.max(1) as u64).min(100) as u32);
}

/// How a change ended: whether Windows has to restart for it.
fn done(hr: HRESULT) -> crate::Result<bool> {
    let restart = ERROR_SUCCESS_REBOOT_REQUIRED;
    if hr.0 as u32 == restart.0 || hr == restart.to_hresult() {
        return Ok(true);
    }
    hr.ok().map(|()| false)
}

impl Session {
    pub fn open() -> crate::Result<Self> {
        // SAFETY: the library of System32; the functions as documented, with strings that
        // outlive the calls.
        unsafe {
            let lib = LoadLibraryExW(w!("dismapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            // From here on it is closed whatever happens.
            let mut me = Self { lib, id: 0 };
            // Errors only, in DISM's own log.
            me.function::<Initialize>(s!("DismInitialize"))?(0, PCWSTR::null(), PCWSTR::null())
                .ok()?;
            let open = me.function::<OpenSession>(s!("DismOpenSession"))?;
            open(ONLINE, PCWSTR::null(), PCWSTR::null(), &mut me.id).ok()?;
            Ok(me)
        }
    }

    /// # Safety
    /// `F` must be the type of the function of that name.
    unsafe fn function<F: Copy>(&self, name: PCSTR) -> crate::Result<F> {
        // SAFETY: a loaded library; the caller says what the function is.
        unsafe {
            let f = GetProcAddress(self.lib, name).ok_or_else(crate::Error::from_thread)?;
            Ok(core::mem::transmute_copy::<_, F>(&f))
        }
    }

    fn names(
        &self,
        get: impl FnOnce(*mut *mut RawNamed, *mut u32) -> crate::Result<()>,
    ) -> crate::Result<Vec<Named>> {
        let mut list = core::ptr::null_mut();
        let mut n = 0u32;
        get(&mut list, &mut n)?;
        let mut out = Vec::new();
        // SAFETY: DISM made an array of `n`, which is read unaligned and given back once.
        unsafe {
            for i in 0..n as usize {
                let one = list.add(i).read_unaligned();
                let (name, state) = (one.name, one.state);
                if let Ok(name) = name.to_string() {
                    let state = State::of(state);
                    out.push(Named { name, state });
                }
            }
            if !list.is_null()
                && let Ok(delete) = self.function::<Delete>(s!("DismDelete"))
            {
                let _ = delete(list.cast());
            }
        }
        Ok(out)
    }

    /// "Windows features", by their names.
    pub fn features(&self) -> crate::Result<Vec<Named>> {
        // SAFETY: as in `open`; an open session.
        unsafe {
            let f = self.function::<GetFeatures>(s!("DismGetFeatures"))?;
            self.names(|list, n| f(self.id, PCWSTR::null(), 0, list, n).ok())
        }
    }

    /// "Optional features", by their names: "OpenSSH.Server~~~~0.0.1.0".
    pub fn capabilities(&self) -> crate::Result<Vec<Named>> {
        // SAFETY: as in `open`; an open session.
        unsafe {
            let f = self.function::<GetCapabilities>(s!("DismGetCapabilities"))?;
            self.names(|list, n| f(self.id, list, n).ok())
        }
    }

    /// Turns a feature on, with those it needs, or off; `step` is told how far it is
    /// (percent). Whether Windows has to restart for it.
    pub fn set_feature(
        &self,
        name: &str,
        on: bool,
        mut step: &mut dyn FnMut(u32),
    ) -> crate::Result<bool> {
        let w = crate::wide(name);
        let (w, no) = (PCWSTR(w.as_ptr()), PCWSTR::null());
        let user = (&raw mut step).cast::<c_void>();
        let null = core::ptr::null_mut();
        // SAFETY: as in `open`; an open session, and `step` outlives the calls.
        done(unsafe {
            if on {
                let f = self.function::<EnableFeature>(s!("DismEnableFeature"))?;
                f(
                    self.id,
                    w,
                    no,
                    0,
                    false.into(),
                    core::ptr::null(),
                    0,
                    true.into(),
                    null,
                    Some(progress),
                    user,
                )
            } else {
                let f = self.function::<DisableFeature>(s!("DismDisableFeature"))?;
                f(self.id, w, no, false.into(), null, Some(progress), user)
            }
        })
    }

    /// Adds or removes a capability, as [`Session::set_feature`] does. Adding one downloads
    /// it from Microsoft.
    pub fn set_capability(
        &self,
        name: &str,
        on: bool,
        mut step: &mut dyn FnMut(u32),
    ) -> crate::Result<bool> {
        let w = crate::wide(name);
        let w = PCWSTR(w.as_ptr());
        let user = (&raw mut step).cast::<c_void>();
        let null = core::ptr::null_mut();
        // SAFETY: as in `set_feature`.
        done(unsafe {
            if on {
                let f = self.function::<AddCapability>(s!("DismAddCapability"))?;
                let no = core::ptr::null();
                f(self.id, w, false.into(), no, 0, null, Some(progress), user)
            } else {
                let f = self.function::<RemoveCapability>(s!("DismRemoveCapability"))?;
                f(self.id, w, null, Some(progress), user)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when_a_restart_is_needed() {
        assert!(!done(HRESULT(0)).unwrap());
        assert!(done(HRESULT(3010)).unwrap());
        assert!(done(ERROR_SUCCESS_REBOOT_REQUIRED.to_hresult()).unwrap());
        assert!(done(HRESULT(0x80070005u32 as i32)).is_err());
        assert_eq!(size_of::<RawNamed>(), 12);
    }

    /// Reads only; needs an administrator.
    #[test]
    #[ignore]
    fn lists_features() {
        let s = Session::open().unwrap();
        for f in s.features().unwrap() {
            println!("{:?} {}", f.state, f.name);
        }
        let caps = s.capabilities().unwrap();
        println!("{} capabilities", caps.len());
        for f in caps.iter().filter(|c| !c.name.starts_with("Language")) {
            println!("{:?} {}", f.state, f.name);
        }
    }
}
