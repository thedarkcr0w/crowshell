//! Graphics cards in detail.
//!
//! - [`Nvml`]: everything NVIDIA's management library reports (see `crate::nvidia` for the
//!   loading rules). Functions an older driver lacks are skipped, and figures a card does not
//!   report are `None`. Reference: <https://docs.nvidia.com/deploy/nvml-api/index.html>
//! - [`adapters`]: what the graphics kernel keeps for every card, any maker: temperature, fan,
//!   memory clock, core clock and voltage, as Task Manager reads them.
//!   <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata>,
//!   <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_node_perfdata>

use core::ffi::c_void;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTER_PERFDATACAPS, D3DKMT_CLOSEADAPTER,
    D3DKMT_NODE_PERFDATA, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMT_UMDFILENAMEINFO, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
    KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERPERFDATA_CAPS, KMTQAITYPE_NODEPERFDATA,
    KMTQAITYPE_UMDRIVERNAME, KMTQUERYADAPTERINFOTYPE, KMTUMDVERSION_DX11,
};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, LUID};

use crate::nvidia::sym;

type Dev = *mut c_void;
type FnVoid = unsafe extern "C" fn() -> i32;
type FnCount = unsafe extern "C" fn(*mut u32) -> i32;
type FnHandle = unsafe extern "C" fn(u32, *mut Dev) -> i32;
type FnU32 = unsafe extern "C" fn(Dev, *mut u32) -> i32;
type FnU64 = unsafe extern "C" fn(Dev, *mut u64) -> i32;
type FnU32Arg = unsafe extern "C" fn(Dev, u32, *mut u32) -> i32;
type FnSet = unsafe extern "C" fn(Dev, u32, u32) -> i32;
type FnArg = unsafe extern "C" fn(Dev, u32) -> i32;
type FnPair = unsafe extern "C" fn(Dev, *mut u32, *mut u32) -> i32;
type FnTriple = unsafe extern "C" fn(Dev, *mut u32, *mut u32, *mut u32) -> i32;
type FnText = unsafe extern "C" fn(Dev, *mut u8, u32) -> i32;
type FnSysText = unsafe extern "C" fn(*mut u8, u32) -> i32;
type FnUtil = unsafe extern "C" fn(Dev, *mut [u32; 2]) -> i32;
type FnMem = unsafe extern "C" fn(Dev, *mut [u64; 3]) -> i32;
type FnFanRpm = unsafe extern "C" fn(Dev, *mut [u32; 3]) -> i32;
type FnFields = unsafe extern "C" fn(Dev, i32, *mut FieldValue) -> i32;

/// `nvmlFieldValue_t`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FieldValue {
    field: u32,
    scope: u32,
    timestamp: i64,
    latency_us: i64,
    value_type: u32,
    nvml_return: u32,
    value: u64,
}

const OK: i32 = 0;
/// `NVML_FI_DEV_MEMORY_TEMP`.
const FI_MEMORY_TEMP: u32 = 82;

/// Why the clocks are held where they are (`nvmlClocksEventReason*`), in words.
const REASONS: [(u64, &str); 9] = [
    (0x1, "idle"),
    (0x2, "set by an application"),
    (0x4, "power limit"),
    (0x8, "hardware slowdown"),
    (0x10, "sync boost"),
    (0x20, "too hot (driver)"),
    (0x40, "too hot (hardware)"),
    (0x80, "power brake"),
    (0x100, "display clock"),
];

/// The reasons in words; "none" when nothing holds the clocks back.
pub fn reasons_text(bits: u64) -> String {
    let known: Vec<&str> = REASONS
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, t)| *t)
        .collect();
    if known.is_empty() {
        "none".into()
    } else {
        known.join(", ")
    }
}

/// What does not change while the card runs.
#[derive(Clone, Debug, Default)]
pub struct CardInfo {
    pub name: String,
    pub vbios: Option<String>,
    pub driver: Option<String>,
    pub max_graphics_mhz: Option<u32>,
    pub max_sm_mhz: Option<u32>,
    pub max_mem_mhz: Option<u32>,
    pub max_video_mhz: Option<u32>,
    pub pcie_max_gen: Option<u32>,
    pub pcie_max_width: Option<u32>,
    pub power_default_w: Option<f32>,
    pub power_min_w: Option<f32>,
    pub power_max_w: Option<f32>,
    pub slowdown_c: Option<u32>,
    pub shutdown_c: Option<u32>,
    pub cores: Option<u32>,
}

/// One reading; what the card does not report is `None`.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub temp_c: Option<u32>,
    pub memory_temp_c: Option<u32>,
    /// (percent, revolutions per minute) of each fan.
    pub fans: Vec<(Option<u32>, Option<u32>)>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    /// Energy since the driver loaded, joules.
    pub energy_j: Option<f64>,
    pub graphics_mhz: Option<u32>,
    pub sm_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub video_mhz: Option<u32>,
    pub pstate: Option<u32>,
    pub reasons: Option<u64>,
    pub load_pct: Option<u32>,
    pub mem_load_pct: Option<u32>,
    pub encoder_pct: Option<u32>,
    pub decoder_pct: Option<u32>,
    /// (sessions, average frames per second, average latency in µs).
    pub encoder: Option<(u32, u32, u32)>,
    /// (used, total) bytes.
    pub memory: Option<(u64, u64)>,
    pub bar1: Option<(u64, u64)>,
    pub pcie_gen: Option<u32>,
    pub pcie_width: Option<u32>,
    /// KB/s the card sends and receives, measured over 20 ms each.
    pub pcie_tx: Option<u32>,
    pub pcie_rx: Option<u32>,
    pub pcie_replays: Option<u32>,
}

#[derive(Default)]
struct Table {
    temperature: Option<FnU32Arg>,
    threshold: Option<FnU32Arg>,
    power: Option<FnU32>,
    limit: Option<FnU32>,
    limit_default: Option<FnU32>,
    limits: Option<FnPair>,
    energy: Option<FnU64>,
    fan_count: Option<FnU32>,
    fan: Option<FnU32Arg>,
    fan_rpm: Option<FnFanRpm>,
    fan_range: Option<FnPair>,
    fan_policy: Option<FnU32Arg>,
    set_fan: Option<FnSet>,
    auto_fan: Option<FnArg>,
    set_fan_policy: Option<FnSet>,
    clock: Option<FnU32Arg>,
    max_clock: Option<FnU32Arg>,
    pstate: Option<FnU32>,
    reasons: Option<FnU64>,
    util: Option<FnUtil>,
    encoder: Option<FnPair>,
    decoder: Option<FnPair>,
    encoder_stats: Option<FnTriple>,
    memory: Option<FnMem>,
    bar1: Option<FnMem>,
    pcie_gen: Option<FnU32>,
    pcie_width: Option<FnU32>,
    pcie_max_gen: Option<FnU32>,
    pcie_max_width: Option<FnU32>,
    pcie_rate: Option<FnU32Arg>,
    pcie_replays: Option<FnU32>,
    fields: Option<FnFields>,
    cores: Option<FnU32>,
}

/// An NVML session with every NVIDIA card. Not `Send`.
pub struct Nvml {
    lib: HMODULE,
    shutdown: FnVoid,
    devices: Vec<(Dev, CardInfo)>,
    t: Table,
}

fn text(f: impl FnOnce(*mut u8, u32) -> i32) -> Option<String> {
    let mut buf = [0u8; 96];
    (f(buf.as_mut_ptr(), buf.len() as u32) == OK).then(|| super::latin1(&buf, 0, buf.len()))
}

fn u32_of(f: Option<FnU32>, d: Dev) -> Option<u32> {
    let mut v = 0;
    // SAFETY: a live device handle and a valid out-pointer.
    (unsafe { f?(d, &mut v) } == OK).then_some(v)
}

fn u64_of(f: Option<FnU64>, d: Dev) -> Option<u64> {
    let mut v = 0;
    // SAFETY: as above.
    (unsafe { f?(d, &mut v) } == OK).then_some(v)
}

fn arg_of(f: Option<FnU32Arg>, d: Dev, a: u32) -> Option<u32> {
    let mut v = 0;
    // SAFETY: as above.
    (unsafe { f?(d, a, &mut v) } == OK).then_some(v)
}

fn pair_of(f: Option<FnPair>, d: Dev) -> Option<(u32, u32)> {
    let (mut a, mut b) = (0, 0);
    // SAFETY: as above, two out-pointers.
    (unsafe { f?(d, &mut a, &mut b) } == OK).then_some((a, b))
}

fn mem_of(f: Option<FnMem>, d: Dev) -> Option<[u64; 3]> {
    let mut m = [0u64; 3];
    // SAFETY: as above; nvmlMemory_t and nvmlBAR1Memory_t are three u64.
    (unsafe { f?(d, &mut m) } == OK).then_some(m)
}

fn watts(mw: u32) -> f32 {
    mw as f32 / 1000.0
}

impl Table {
    /// (percent, revolutions per minute) of each fan.
    fn fans(&self, d: Dev) -> Vec<(Option<u32>, Option<u32>)> {
        (0..u32_of(self.fan_count, d).unwrap_or(0).min(8))
            .map(|k| {
                // nvmlFanSpeedInfo_t, version 1: {version, fan, speed}.
                let mut rpm = [12 | (1 << 24), k, 0];
                let rpm_ok = self
                    .fan_rpm
                    // SAFETY: the struct and its version are as nvml.h declares them.
                    .is_some_and(|f| unsafe { f(d, &mut rpm) } == OK);
                (arg_of(self.fan, d, k), rpm_ok.then_some(rpm[2]))
            })
            .collect()
    }

    fn memory_temp(&self, d: Dev) -> Option<u32> {
        let mut field = FieldValue {
            field: FI_MEMORY_TEMP,
            ..Default::default()
        };
        let ok = self
            .fields
            // SAFETY: one entry of the documented struct.
            .is_some_and(|f| unsafe { f(d, 1, &mut field) } == OK)
            && field.nvml_return == OK as u32;
        ok.then_some((field.value & 0xFFFF_FFFF) as u32)
            .filter(|v| (1..150).contains(v))
    }
}

/// What one fan of a card is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FanNow {
    pub percent: Option<u32>,
    pub rpm: Option<u32>,
    /// Somebody set its speed (`NVML_FAN_POLICY_MANUAL`); the driver decides otherwise.
    pub manual: Option<bool>,
}

/// Fans and temperatures only, which is quickly read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cooling {
    pub core_c: Option<u32>,
    pub memory_c: Option<u32>,
    pub fans: Vec<FanNow>,
}

/// What NVML says went wrong, in words.
fn refusal(code: i32) -> &'static str {
    match code {
        3 => "the driver doesn't offer it for this card",
        4 => "it needs an administrator",
        15 => "the graphics card doesn't answer",
        _ => "the graphics driver refused",
    }
}

/// `NVML_FAN_POLICY_MANUAL`; 0 is the driver's own curve.
const POLICY_MANUAL: u32 = 1;

/// Controlling the fans. `nvmlDeviceSetFanSpeed_v2` makes a fan's policy manual and
/// `nvmlDeviceSetDefaultFanSpeed_v2` has the driver decide again; both need an administrator.
/// A speed stays set after this process ends, until it is given back or the driver is loaded
/// again. <https://docs.nvidia.com/deploy/nvml-api/api/group__nvmlDeviceCommands.html>
impl Nvml {
    pub fn cooling(&self, i: usize) -> Option<Cooling> {
        let (d, t) = (self.devices.get(i)?.0, &self.t);
        let fans = t.fans(d).into_iter().zip(0..);
        Some(Cooling {
            core_c: arg_of(t.temperature, d, 0),
            memory_c: t.memory_temp(d),
            fans: fans
                .map(|((percent, rpm), k)| FanNow {
                    percent,
                    rpm,
                    manual: arg_of(t.fan_policy, d, k).map(|p| p == POLICY_MANUAL),
                })
                .collect(),
        })
    }

    /// The lowest and highest percentage the fans of card `i` can be set to.
    pub fn fan_range(&self, i: usize) -> Option<(u32, u32)> {
        pair_of(self.t.fan_range, self.devices.get(i)?.0)
    }

    /// The driver lets fans be set, and given back.
    pub fn sets_fans(&self) -> bool {
        self.t.set_fan.is_some() && self.t.auto_fan.is_some()
    }

    /// Has fan `fan` of card `i` run at `percent`.
    pub fn set_fan(&self, i: usize, fan: u32, percent: u32) -> Result<(), &'static str> {
        let (Some((d, _)), Some(f)) = (self.devices.get(i), self.t.set_fan) else {
            return Err(refusal(3));
        };
        // SAFETY: a live device; the driver checks the fan and the speed.
        match unsafe { f(*d, fan, percent) } {
            OK => Ok(()),
            e => Err(refusal(e)),
        }
    }

    /// Gives fan `fan` of card `i` back to the driver.
    pub fn automatic_fan(&self, i: usize, fan: u32) -> Result<(), &'static str> {
        let (Some((d, _)), Some(f)) = (self.devices.get(i), self.t.auto_fan) else {
            return Err(refusal(3));
        };
        // SAFETY: as above.
        let code = unsafe { f(*d, fan) };
        // Some drivers set the default speed and leave the policy manual.
        if arg_of(self.t.fan_policy, *d, fan) == Some(POLICY_MANUAL)
            && let Some(policy) = self.t.set_fan_policy
        {
            // SAFETY: as above.
            return match unsafe { policy(*d, fan, 0) } {
                OK => Ok(()),
                e => Err(refusal(e)),
            };
        }
        match code {
            OK => Ok(()),
            e => Err(refusal(e)),
        }
    }
}

impl Nvml {
    /// `None` on a PC without an NVIDIA driver.
    pub fn open() -> Option<Self> {
        let lib = crate::nvidia::library()?;
        let close = || {
            // SAFETY: the module loaded above, released once.
            let _ = unsafe { FreeLibrary(lib) };
        };
        // SAFETY: each type matches the nvml.h declaration of that export.
        let (init, shutdown, handle, count) = unsafe {
            (
                sym::<FnVoid>(lib, b"nvmlInit_v2\0"),
                sym::<FnVoid>(lib, b"nvmlShutdown\0"),
                sym::<FnHandle>(lib, b"nvmlDeviceGetHandleByIndex_v2\0"),
                sym::<FnCount>(lib, b"nvmlDeviceGetCount_v2\0"),
            )
        };
        let (Some(init), Some(shutdown), Some(handle), Some(count)) =
            (init, shutdown, handle, count)
        else {
            close();
            return None;
        };
        // SAFETY: as above; a missing export is `None` and never called.
        let t = unsafe {
            Table {
                temperature: sym(lib, b"nvmlDeviceGetTemperature\0"),
                threshold: sym(lib, b"nvmlDeviceGetTemperatureThreshold\0"),
                power: sym(lib, b"nvmlDeviceGetPowerUsage\0"),
                limit: sym(lib, b"nvmlDeviceGetEnforcedPowerLimit\0"),
                limit_default: sym(lib, b"nvmlDeviceGetPowerManagementDefaultLimit\0"),
                limits: sym(lib, b"nvmlDeviceGetPowerManagementLimitConstraints\0"),
                energy: sym(lib, b"nvmlDeviceGetTotalEnergyConsumption\0"),
                fan_count: sym(lib, b"nvmlDeviceGetNumFans\0"),
                fan: sym(lib, b"nvmlDeviceGetFanSpeed_v2\0"),
                fan_rpm: sym(lib, b"nvmlDeviceGetFanSpeedRPM\0"),
                fan_range: sym(lib, b"nvmlDeviceGetMinMaxFanSpeed\0"),
                fan_policy: sym(lib, b"nvmlDeviceGetFanControlPolicy_v2\0"),
                set_fan: sym(lib, b"nvmlDeviceSetFanSpeed_v2\0"),
                auto_fan: sym(lib, b"nvmlDeviceSetDefaultFanSpeed_v2\0"),
                set_fan_policy: sym(lib, b"nvmlDeviceSetFanControlPolicy\0"),
                clock: sym(lib, b"nvmlDeviceGetClockInfo\0"),
                max_clock: sym(lib, b"nvmlDeviceGetMaxClockInfo\0"),
                pstate: sym(lib, b"nvmlDeviceGetPerformanceState\0"),
                reasons: sym(lib, b"nvmlDeviceGetCurrentClocksEventReasons\0")
                    .or_else(|| sym(lib, b"nvmlDeviceGetCurrentClocksThrottleReasons\0")),
                util: sym(lib, b"nvmlDeviceGetUtilizationRates\0"),
                encoder: sym(lib, b"nvmlDeviceGetEncoderUtilization\0"),
                decoder: sym(lib, b"nvmlDeviceGetDecoderUtilization\0"),
                encoder_stats: sym(lib, b"nvmlDeviceGetEncoderStats\0"),
                memory: sym(lib, b"nvmlDeviceGetMemoryInfo\0"),
                bar1: sym(lib, b"nvmlDeviceGetBAR1MemoryInfo\0"),
                pcie_gen: sym(lib, b"nvmlDeviceGetCurrPcieLinkGeneration\0"),
                pcie_width: sym(lib, b"nvmlDeviceGetCurrPcieLinkWidth\0"),
                pcie_max_gen: sym(lib, b"nvmlDeviceGetMaxPcieLinkGeneration\0"),
                pcie_max_width: sym(lib, b"nvmlDeviceGetMaxPcieLinkWidth\0"),
                pcie_rate: sym(lib, b"nvmlDeviceGetPcieThroughput\0"),
                pcie_replays: sym(lib, b"nvmlDeviceGetPcieReplayCounter\0"),
                fields: sym(lib, b"nvmlDeviceGetFieldValues\0"),
                cores: sym(lib, b"nvmlDeviceGetNumGpuCores\0"),
            }
        };
        // SAFETY: documented call; paired with nvmlShutdown in Drop.
        if unsafe { init() } != OK {
            close();
            return None;
        }
        // SAFETY: each type matches the nvml.h declaration of that export.
        let (name, vbios, driver) = unsafe {
            (
                sym::<FnText>(lib, b"nvmlDeviceGetName\0"),
                sym::<FnText>(lib, b"nvmlDeviceGetVbiosVersion\0"),
                sym::<FnSysText>(lib, b"nvmlSystemGetDriverVersion\0"),
            )
        };
        // SAFETY: a buffer with its length.
        let driver = driver.and_then(|f| text(|p, n| unsafe { f(p, n) }));
        let mut n = 0;
        // SAFETY: a valid out-pointer.
        unsafe { count(&mut n) };
        let mut devices = Vec::new();
        for i in 0..n.min(8) {
            let mut d: Dev = core::ptr::null_mut();
            // SAFETY: a valid out-pointer.
            if unsafe { handle(i, &mut d) } != OK || d.is_null() {
                continue;
            }
            let limits = pair_of(t.limits, d);
            let info = CardInfo {
                name: name
                    // SAFETY: a live device and a buffer with its length.
                    .and_then(|f| text(|p, n| unsafe { f(d, p, n) }))
                    .unwrap_or_else(|| "NVIDIA GPU".into()),
                // SAFETY: as above.
                vbios: vbios.and_then(|f| text(|p, n| unsafe { f(d, p, n) })),
                driver: driver.clone(),
                max_graphics_mhz: arg_of(t.max_clock, d, 0),
                max_sm_mhz: arg_of(t.max_clock, d, 1),
                max_mem_mhz: arg_of(t.max_clock, d, 2),
                max_video_mhz: arg_of(t.max_clock, d, 3),
                pcie_max_gen: u32_of(t.pcie_max_gen, d),
                pcie_max_width: u32_of(t.pcie_max_width, d),
                power_default_w: u32_of(t.limit_default, d).map(watts),
                power_min_w: limits.map(|l| watts(l.0)),
                power_max_w: limits.map(|l| watts(l.1)),
                shutdown_c: arg_of(t.threshold, d, 0),
                slowdown_c: arg_of(t.threshold, d, 1),
                cores: u32_of(t.cores, d),
            };
            devices.push((d, info));
        }
        Some(Self {
            lib,
            shutdown,
            devices,
            t,
        })
    }

    pub fn cards(&self) -> impl Iterator<Item = &CardInfo> {
        self.devices.iter().map(|(_, i)| i)
    }

    /// Reads card `i`. PCIe traffic takes the driver 40 ms to measure: only when `traffic`.
    pub fn read(&self, i: usize, traffic: bool) -> Option<Reading> {
        let (d, t) = (self.devices.get(i)?.0, &self.t);
        let mut util = [0u32; 2];
        let util_ok = t
            .util
            // SAFETY: nvmlUtilization_t is two u32; a live device.
            .is_some_and(|f| unsafe { f(d, &mut util) } == OK);
        let (mut s, mut fps, mut lat) = (0, 0, 0);
        let enc_ok = t
            .encoder_stats
            // SAFETY: three valid out-pointers.
            .is_some_and(|f| unsafe { f(d, &mut s, &mut fps, &mut lat) } == OK);
        Some(Reading {
            temp_c: arg_of(t.temperature, d, 0),
            memory_temp_c: t.memory_temp(d),
            fans: t.fans(d),
            power_w: u32_of(t.power, d).map(watts),
            power_limit_w: u32_of(t.limit, d).map(watts),
            energy_j: u64_of(t.energy, d).map(|mj| mj as f64 / 1000.0),
            graphics_mhz: arg_of(t.clock, d, 0),
            sm_mhz: arg_of(t.clock, d, 1),
            mem_mhz: arg_of(t.clock, d, 2),
            video_mhz: arg_of(t.clock, d, 3),
            pstate: u32_of(t.pstate, d).filter(|p| *p <= 15),
            reasons: u64_of(t.reasons, d),
            load_pct: util_ok.then_some(util[0]),
            mem_load_pct: util_ok.then_some(util[1]),
            encoder_pct: pair_of(t.encoder, d).map(|p| p.0),
            decoder_pct: pair_of(t.decoder, d).map(|p| p.0),
            encoder: enc_ok.then_some((s, fps, lat)),
            memory: mem_of(t.memory, d).map(|m| (m[2], m[0])),
            bar1: mem_of(t.bar1, d).map(|m| (m[2], m[0])),
            pcie_gen: u32_of(t.pcie_gen, d),
            pcie_width: u32_of(t.pcie_width, d),
            pcie_tx: traffic.then(|| arg_of(t.pcie_rate, d, 0)).flatten(),
            pcie_rx: traffic.then(|| arg_of(t.pcie_rate, d, 1)).flatten(),
            pcie_replays: u32_of(t.pcie_replays, d),
        })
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

/// A graphics adapter as the graphics kernel knows it.
pub struct Adapter {
    pub name: String,
    pub vendor: u32,
    pub vram: u64,
    pub shared: u64,
    luid: LUID,
    handle: u32,
}

/// What the graphics kernel reports for an adapter; zero means the driver does not say, and
/// reads as `None` here.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wddm {
    pub temp_c: Option<f32>,
    pub warning_c: Option<f32>,
    pub max_c: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub max_fan_rpm: Option<u32>,
    /// Share of the board's power limit, percent.
    pub power_pct: Option<f32>,
    pub mem_mhz: Option<f32>,
    pub core_mhz: Option<f32>,
    pub core_max_mhz: Option<f32>,
    /// Core voltage, volts.
    pub volts: Option<f32>,
    pub pcie_bytes: Option<u64>,
}

impl Adapter {
    /// "0x00000000_0x000142E5", as GPU counters name the adapter.
    pub fn counter_luid(&self) -> String {
        format!("0x{:08X}_0x{:08X}", self.luid.HighPart, self.luid.LowPart)
    }

    fn query<T: Default>(&self, kind: KMTQUERYADAPTERINFOTYPE, v: &mut T) -> bool {
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.handle,
            Type: kind,
            pPrivateDriverData: (v as *mut T).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        // SAFETY: an open adapter; `v` is the documented struct for `kind` (every caller
        // below pairs them) and outlives the call.
        unsafe { D3DKMTQueryAdapterInfo(&mut q) }.is_ok()
    }

    /// The file of its driver that programs load.
    pub fn driver(&self) -> Option<std::path::PathBuf> {
        let mut v = D3DKMT_UMDFILENAMEINFO {
            Version: KMTUMDVERSION_DX11,
            ..Default::default()
        };
        if !self.query(KMTQAITYPE_UMDRIVERNAME, &mut v) {
            return None;
        }
        let n = v.UmdFileName.iter().position(|&c| c == 0)?;
        Some(String::from_utf16_lossy(&v.UmdFileName[..n]).into())
    }

    pub fn read(&self) -> Wddm {
        let mut p = D3DKMT_ADAPTER_PERFDATA::default();
        let perf = self.query(KMTQAITYPE_ADAPTERPERFDATA, &mut p);
        let mut caps = D3DKMT_ADAPTER_PERFDATACAPS::default();
        let caps_ok = self.query(KMTQAITYPE_ADAPTERPERFDATA_CAPS, &mut caps);
        let mut n = D3DKMT_NODE_PERFDATA::default(); // node 0: the 3D engine
        let node = self.query(KMTQAITYPE_NODEPERFDATA, &mut n);
        let some = |ok: bool, v: f32| (ok && v > 0.0).then_some(v);
        Wddm {
            temp_c: some(perf, p.Temperature as f32 / 10.0),
            warning_c: some(caps_ok, caps.TemperatureWarning as f32 / 10.0),
            max_c: some(caps_ok, caps.TemperatureMax as f32 / 10.0),
            fan_rpm: (perf && p.FanRPM > 0).then_some(p.FanRPM),
            max_fan_rpm: (caps_ok && caps.MaxFanRPM > 0).then_some(caps.MaxFanRPM),
            power_pct: some(perf, p.Power as f32 / 10.0),
            mem_mhz: some(perf, p.MemoryFrequency as f32 / 1e6),
            core_mhz: some(node, n.Frequency as f32 / 1e6),
            core_max_mhz: some(node, n.MaxFrequency as f32 / 1e6),
            volts: some(node, n.Voltage as f32 / 1000.0),
            pcie_bytes: (perf && p.PCIEBandwidth > 0).then_some(p.PCIEBandwidth),
        }
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        let c = D3DKMT_CLOSEADAPTER {
            hAdapter: self.handle,
        };
        // SAFETY: the adapter opened in `adapters`, closed once.
        let _ = unsafe { D3DKMTCloseAdapter(&c) };
    }
}

/// Every hardware graphics adapter, opened for questions.
pub fn adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    // SAFETY: plain factory creation.
    let Ok(f) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out: Vec<Adapter> = Vec::new();
    for i in 0.. {
        // SAFETY: enumeration ends with an error.
        let Ok(a) = (unsafe { f.EnumAdapters1(i) }) else {
            break;
        };
        // SAFETY: a live adapter.
        let Ok(d) = (unsafe { a.GetDesc1() }) else {
            continue;
        };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || out.iter().any(|o| o.luid == d.AdapterLuid)
        {
            continue;
        }
        let mut open = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: d.AdapterLuid,
            hAdapter: 0,
        };
        // SAFETY: `open` outlives the call; the handle is closed on drop.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
            continue;
        }
        let n = d.Description.iter().position(|&c| c == 0).unwrap_or(128);
        out.push(Adapter {
            name: String::from_utf16_lossy(&d.Description[..n]),
            vendor: d.VendorId,
            vram: d.DedicatedVideoMemory as u64,
            shared: d.SharedSystemMemory as u64,
            luid: d.AdapterLuid,
            handle: open.hAdapter,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_reasons_read_as_words() {
        assert_eq!(reasons_text(0), "none");
        assert_eq!(reasons_text(0x1), "idle");
        assert_eq!(reasons_text(0x4 | 0x40), "power limit, too hot (hardware)");
    }

    #[test]
    fn field_value_matches_nvml_h() {
        assert_eq!(size_of::<FieldValue>(), 40);
    }

    #[test]
    fn reads_whatever_is_fitted() {
        for a in adapters() {
            eprintln!("{} {} {:?}", a.name, a.counter_luid(), a.read());
        }
        if let Some(n) = Nvml::open() {
            for (i, c) in n.cards().enumerate() {
                eprintln!("{c:?}\n{:?}", n.read(i, true));
            }
        }
    }
}
