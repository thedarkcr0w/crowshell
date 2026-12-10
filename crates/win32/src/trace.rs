//! How long starting takes: with `CROWSHELL_TRACE_START=1`, [`mark`] prints how long after the
//! process was made something was done, with the CPU time, the page faults and the private memory
//! until then (and what of it the heaps use and have), and the time of day (UTC). With another value, that is the folder the lines are written to, one
//! file per process, so that a sign-in can be read afterwards.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemtimepreciseasfiletime>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-getprocessmemoryinfo>

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

enum To {
    Console,
    File(Mutex<File>),
}

fn to() -> Option<&'static To> {
    static TO: OnceLock<Option<To>> = OnceLock::new();
    let open = || {
        let v = std::env::var("CROWSHELL_TRACE_START").ok()?;
        if v == "1" {
            return Some(To::Console);
        }
        if crate::taskmanager::standing_in() {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let name = exe.file_stem()?.to_string_lossy().into_owned();
        let file = format!("start-{name}-{}.txt", std::process::id());
        Some(To::File(Mutex::new(
            File::create(Path::new(&v).join(file)).ok()?,
        )))
    };
    TO.get_or_init(open).as_ref()
}

/// Whether anybody wants to know.
pub fn on() -> bool {
    to().is_some()
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// What starting took until now.
pub struct Took {
    /// Milliseconds since the process was made, and of processor time.
    pub ms: f64,
    pub cpu_ms: f64,
    pub faults: u32,
    /// Private bytes.
    pub private: u64,
    /// The time of day, UTC, in 100 ns.
    now: u64,
}

pub fn since_start() -> Took {
    let (mut made, mut ended) = (FILETIME::default(), FILETIME::default());
    let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the pseudo-handle of this process; every out-pointer outlives its call, the
    // structure begins with the one the call is declared with, and the size is its own.
    let now = unsafe {
        let me = GetCurrentProcess();
        let _ = GetProcessTimes(me, &mut made, &mut ended, &mut kernel, &mut user);
        let _ = GetProcessMemoryInfo(me, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size);
        ticks(GetSystemTimePreciseAsFileTime())
    };
    let ms = |t: u64| t as f64 / 10_000.0;
    Took {
        ms: ms(now.saturating_sub(ticks(made))),
        cpu_ms: ms(ticks(kernel) + ticks(user)),
        faults: m.PageFaultCount,
        private: m.PrivateUsage as u64,
        now,
    }
}

/// Notes that `what` was done.
pub fn mark(what: &str) {
    let Some(to) = to() else { return };
    let t = since_start();
    let day = (t.now / 10_000) % 86_400_000;
    let (h, m, s, ms) = (
        day / 3_600_000,
        day / 60_000 % 60,
        day / 1000 % 60,
        day % 1000,
    );
    let heaps = crate::memory::heaps();
    let mb = |b: u64| b as f64 / 1048576.0;
    let line = format!(
        "{h:02}:{m:02}:{s:02}.{ms:03}  {:8.1} ms  cpu {:6.1}  faults {:6}  private {:6.2} MB  \
         heaps {:6.2} of {:6.2}  {what}\n",
        t.ms,
        t.cpu_ms,
        t.faults,
        mb(t.private),
        mb(heaps.used),
        mb(heaps.committed)
    );
    match to {
        To::Console => eprint!("start: {line}"),
        To::File(f) => {
            if let Ok(mut f) = f.lock() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}

/// Does [`mark`] the first time only.
pub struct Once(AtomicBool);

impl Once {
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    pub fn mark(&self, what: &str) {
        if on() && !self.0.swap(true, Ordering::Relaxed) {
            mark(what);
        }
    }
}

impl Default for Once {
    fn default() -> Self {
        Self::new()
    }
}
