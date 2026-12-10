//! NVIDIA GPU sensors through NVML, the management library the NVIDIA driver installs in
//! System32: temperature, power, fan, clocks, load and memory. Loaded at run time; on PCs
//! without an NVIDIA driver [`Nvml::open`] returns `None`.
//!
//! - NVML API reference: <https://docs.nvidia.com/deploy/nvml-api/index.html>
//!   (`nvmlInit_v2`, `nvmlDeviceGetHandleByIndex_v2`, `nvmlDeviceGetTemperature`,
//!   `nvmlDeviceGetPowerUsage`, `nvmlDeviceGetFanSpeed`, `nvmlDeviceGetClockInfo`,
//!   `nvmlDeviceGetUtilizationRates`, `nvmlDeviceGetMemoryInfo`, `nvmlDeviceGetName`)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>
//!   (`LOAD_LIBRARY_SEARCH_SYSTEM32`: only the driver's copy is ever loaded)
//!
//! System32's nvml.dll only finds the driver's own one, loads it, and stays in the process
//! for good, with the 19 MB that takes. So it is the driver's that is loaded, from where
//! Windows keeps the driver; it goes when it is let go of.

use core::ffi::c_void;

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR, w};

type Device = *mut c_void;
type FnVoid = unsafe extern "C" fn() -> i32;
type FnHandle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type FnU32 = unsafe extern "C" fn(Device, *mut u32) -> i32;
type FnU32Arg = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type FnName = unsafe extern "C" fn(Device, *mut u8, u32) -> i32;
type FnUtil = unsafe extern "C" fn(Device, *mut [u32; 2]) -> i32;
type FnMem = unsafe extern "C" fn(Device, *mut [u64; 3]) -> i32;

const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;
const NVML_CLOCK_GRAPHICS: u32 = 0;
const NVML_CLOCK_MEM: u32 = 2;

/// One reading; fields the GPU does not report are `None`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sensors {
    pub temp_c: Option<u32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub fan_pct: Option<u32>,
    pub core_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub load_pct: Option<u32>,
    /// (used, total) bytes.
    pub memory: Option<(u64, u64)>,
}

/// An initialized NVML session for the first GPU. Shut down on drop.
pub struct Nvml {
    lib: HMODULE,
    device: Device,
    shutdown: FnVoid,
    temperature: FnU32Arg,
    power: FnU32,
    power_limit: Option<FnU32>,
    fan: Option<FnU32>,
    clock: FnU32Arg,
    util: FnUtil,
    mem: FnMem,
    pub name: String,
}

/// Looks up an export and casts it to its documented signature.
///
/// # Safety
/// `T` must be the function pointer type of `name` as declared in `nvml.h`.
pub(crate) unsafe fn sym<T: Copy>(lib: HMODULE, name: &[u8]) -> Option<T> {
    debug_assert_eq!(name.last(), Some(&0));
    // SAFETY: `name` is NUL-terminated; a missing export returns None.
    let f = unsafe { GetProcAddress(lib, PCSTR(name.as_ptr())) }?;
    // SAFETY: function pointers have the same size; the caller guarantees the signature.
    Some(unsafe { core::mem::transmute_copy::<_, T>(&f) })
}

/// Loads NVML: the driver's own, or else the one in System32. To be released with
/// `FreeLibrary`.
pub(crate) fn library() -> Option<HMODULE> {
    let store = crate::startup::expand_env(r"%SystemRoot%\System32\DriverStore\").to_lowercase();
    let adapters = crate::hw::gpu::adapters();
    let file = adapters
        .iter()
        .filter(|a| a.vendor == 0x10DE)
        .filter_map(|a| a.driver())
        .map(|d| d.with_file_name("nvml.dll"))
        .find(|f| f.to_string_lossy().to_lowercase().starts_with(&store) && f.is_file());
    if let Some(f) = file {
        let name = crate::wide(&f.to_string_lossy());
        let from = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: a full path, NUL-terminated, in the folder of drivers, which only Windows
        // writes to.
        if let Ok(lib) = unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, from) } {
            return Some(lib);
        }
    }
    // SAFETY: loads only System32\nvml.dll (the driver's), never from the app folder or PATH.
    unsafe { LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

impl Nvml {
    pub fn open() -> Option<Self> {
        let lib = library()?;
        // SAFETY: each type matches the nvml.h declaration of that export.
        let loaded = unsafe {
            (|| {
                let init: FnVoid = sym(lib, b"nvmlInit_v2\0")?;
                let handle: FnHandle = sym(lib, b"nvmlDeviceGetHandleByIndex_v2\0")?;
                let name: FnName = sym(lib, b"nvmlDeviceGetName\0")?;
                let s = (
                    sym::<FnVoid>(lib, b"nvmlShutdown\0")?,
                    sym::<FnU32Arg>(lib, b"nvmlDeviceGetTemperature\0")?,
                    sym::<FnU32>(lib, b"nvmlDeviceGetPowerUsage\0")?,
                    sym::<FnU32>(lib, b"nvmlDeviceGetPowerManagementLimit\0"),
                    sym::<FnU32>(lib, b"nvmlDeviceGetFanSpeed\0"),
                    sym::<FnU32Arg>(lib, b"nvmlDeviceGetClockInfo\0")?,
                    sym::<FnUtil>(lib, b"nvmlDeviceGetUtilizationRates\0")?,
                    sym::<FnMem>(lib, b"nvmlDeviceGetMemoryInfo\0")?,
                );
                Some((init, handle, name, s))
            })()
        };
        let Some((init, handle, name_fn, s)) = loaded else {
            // SAFETY: the module loaded above, released once.
            let _ = unsafe { FreeLibrary(lib) };
            return None;
        };
        // SAFETY: documented calls with valid out-pointers.
        unsafe {
            if init() != NVML_SUCCESS {
                let _ = FreeLibrary(lib);
                return None;
            }
            let mut device: Device = core::ptr::null_mut();
            if handle(0, &mut device) != NVML_SUCCESS || device.is_null() {
                (s.0)();
                let _ = FreeLibrary(lib);
                return None;
            }
            let mut buf = [0u8; 96];
            let name = if name_fn(device, buf.as_mut_ptr(), buf.len() as u32) == NVML_SUCCESS {
                let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..n]).into_owned()
            } else {
                String::from("NVIDIA GPU")
            };
            Some(Self {
                lib,
                device,
                shutdown: s.0,
                temperature: s.1,
                power: s.2,
                power_limit: s.3,
                fan: s.4,
                clock: s.5,
                util: s.6,
                mem: s.7,
                name,
            })
        }
    }

    pub fn sample(&self) -> Sensors {
        let d = self.device;
        let u32_of = |f: FnU32| {
            let mut v = 0u32;
            // SAFETY: a live device handle and a valid out-pointer.
            (unsafe { f(d, &mut v) } == NVML_SUCCESS).then_some(v)
        };
        let arg_of = |f: FnU32Arg, a: u32| {
            let mut v = 0u32;
            // SAFETY: as above.
            (unsafe { f(d, a, &mut v) } == NVML_SUCCESS).then_some(v)
        };
        let mut util = [0u32; 2];
        let mut mem = [0u64; 3];
        // SAFETY: as above; the structs are nvmlUtilization_t {gpu, memory} and
        // nvmlMemory_t {total, free, used}.
        let (util_ok, mem_ok) = unsafe {
            (
                (self.util)(d, &mut util) == NVML_SUCCESS,
                (self.mem)(d, &mut mem) == NVML_SUCCESS,
            )
        };
        Sensors {
            temp_c: arg_of(self.temperature, NVML_TEMPERATURE_GPU),
            power_w: u32_of(self.power).map(|mw| mw as f32 / 1000.0),
            power_limit_w: self
                .power_limit
                .and_then(u32_of)
                .map(|mw| mw as f32 / 1000.0),
            fan_pct: self.fan.and_then(u32_of),
            core_mhz: arg_of(self.clock, NVML_CLOCK_GRAPHICS),
            mem_mhz: arg_of(self.clock, NVML_CLOCK_MEM),
            load_pct: util_ok.then_some(util[0]),
            memory: mem_ok.then_some((mem[2], mem[0])),
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        // SAFETY: ends the session started in `open`, then releases the module once.
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.lib);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Machine dependent: needs an NVIDIA driver.
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn reads_sensors() {
        let n = Nvml::open().expect("NVML");
        let s = n.sample();
        eprintln!("{} {s:?}", n.name);
        assert!(s.temp_c.is_some_and(|t| (10..110).contains(&t)));
    }
}
