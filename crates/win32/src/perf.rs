//! System performance counters through PDH (Microsoft Learn: "Using the PDH Functions to
//! Consume Counter Data"): per-processor load, disk and network throughput, GPU 3D engine load.
//! English counter names are used, so it works on any display language.

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// One reading of the counters (rates are per second since the previous reading).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// Load of each logical processor, percent, in processor order.
    pub cores: Vec<f64>,
    pub disk_read: f64,
    pub disk_write: f64,
    /// Bytes per second over all network interfaces.
    pub network: f64,
    /// 3D engine load summed over processes, percent; `None` without GPU counters.
    pub gpu: Option<f64>,
}

/// An open PDH query with the counters CrowShell shows. Closed on drop.
pub struct Counters {
    query: PDH_HQUERY,
    cores: PDH_HCOUNTER,
    disk_read: PDH_HCOUNTER,
    disk_write: PDH_HCOUNTER,
    network: PDH_HCOUNTER,
    gpu: Option<PDH_HCOUNTER>,
}

const SUCCESS: u32 = 0;

impl Counters {
    pub fn open() -> crate::Result<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: no data source (live data); `query` outlives the call and is closed in Drop.
        let r = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if r != SUCCESS {
            return Err(windows::core::HRESULT(r as i32).into());
        }
        let add = |path: PCWSTR| -> Option<PDH_HCOUNTER> {
            let mut c = PDH_HCOUNTER::default();
            // SAFETY: live query; `path` is a static NUL-terminated literal; `c` outlives the
            // call.
            (unsafe { PdhAddEnglishCounterW(query, path, 0, &mut c) } == SUCCESS).then_some(c)
        };
        let (Some(cores), Some(disk_read), Some(disk_write), Some(network)) = (
            add(w!(r"\Processor(*)\% Processor Time")),
            add(w!(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec")),
            add(w!(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec")),
            add(w!(r"\Network Interface(*)\Bytes Total/sec")),
        ) else {
            // SAFETY: closes the query opened above.
            unsafe { PdhCloseQuery(query) };
            return Err(crate::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "performance counters unavailable",
            ));
        };
        let gpu = add(w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage"));
        // SAFETY: live query. The first collection only primes rate counters.
        unsafe { PdhCollectQueryData(query) };
        Ok(Self {
            query,
            cores,
            disk_read,
            disk_write,
            network,
            gpu,
        })
    }

    fn value(&self, c: PDH_HCOUNTER) -> f64 {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: live counter; `v` outlives the call; the union is read as a double only
        // because PDH_FMT_DOUBLE was requested and the status says the data is valid.
        unsafe {
            if PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, None, &mut v) == SUCCESS
                && v.CStatus <= 1
            {
                v.Anonymous.doubleValue
            } else {
                0.0
            }
        }
    }

    fn array(&self, c: PDH_HCOUNTER) -> Vec<(String, f64)> {
        counter_array(c)
    }

    /// Collects and reads every counter.
    pub fn sample(&self) -> Sample {
        // SAFETY: live query.
        unsafe { PdhCollectQueryData(self.query) };
        let mut cores: Vec<(usize, f64)> = self
            .array(self.cores)
            .into_iter()
            .filter_map(|(n, v)| n.parse::<usize>().ok().map(|i| (i, v.clamp(0.0, 100.0))))
            .collect();
        cores.sort_by_key(|(i, _)| *i);
        Sample {
            cores: cores.into_iter().map(|(_, v)| v).collect(),
            disk_read: self.value(self.disk_read),
            disk_write: self.value(self.disk_write),
            network: self.array(self.network).iter().map(|(_, v)| v).sum(),
            gpu: self
                .gpu
                .map(|g| self.array(g).iter().map(|(_, v)| v).sum::<f64>().min(100.0)),
        }
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: closes the query (and its counters) opened in `open`, once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// (instance name, value) for a wildcard counter.
fn counter_array(c: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let (mut size, mut count) = (0u32, 0u32);
    // SAFETY: a size query (no buffer).
    let r = unsafe { PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
    if r != PDH_MORE_DATA || size == 0 {
        return Vec::new();
    }
    // u64 storage keeps the item array aligned; names are stored after the items.
    let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
    let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    // SAFETY: `buf` holds at least `size` bytes, aligned for the item struct.
    let r = unsafe {
        PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items))
    };
    if r != SUCCESS {
        return Vec::new();
    }
    // SAFETY: PDH wrote `count` items at the start of `buf`; each name points into `buf`,
    // which lives until this function returns; values are read as doubles as requested.
    unsafe {
        core::slice::from_raw_parts(items, count as usize)
            .iter()
            .filter(|it| it.FmtValue.CStatus <= 1)
            .map(|it| {
                (
                    it.szName.to_string().unwrap_or_default(),
                    it.FmtValue.Anonymous.doubleValue,
                )
            })
            .collect()
    }
}

/// GPU use per process, like Task Manager's GPU column: for each process, the busiest GPU
/// engine type (3D, copy, video decode...), summed over that type's engines.
pub struct GpuByProcess {
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
}

impl GpuByProcess {
    pub fn open() -> crate::Result<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: live data; closed in Drop.
        let r = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if r != SUCCESS {
            return Err(windows::core::HRESULT(r as i32).into());
        }
        let mut engines = PDH_HCOUNTER::default();
        // SAFETY: live query, static path, out-pointer outlives the call.
        let r = unsafe {
            PdhAddEnglishCounterW(
                query,
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                0,
                &mut engines,
            )
        };
        if r != SUCCESS {
            // SAFETY: closes the query opened above.
            unsafe { PdhCloseQuery(query) };
            return Err(windows::core::HRESULT(r as i32).into());
        }
        // SAFETY: primes the counter.
        unsafe { PdhCollectQueryData(query) };
        Ok(Self { query, engines })
    }

    /// Percent per PID.
    pub fn sample(&self) -> std::collections::HashMap<u32, f64> {
        // SAFETY: live query.
        unsafe { PdhCollectQueryData(self.query) };
        let items = counter_array(self.engines);
        let mut per: std::collections::HashMap<(u32, String), f64> = Default::default();
        for (name, v) in items {
            // "pid_1234_luid_0x0_0x13fcd_phys_0_eng_0_engtype_3D"
            let mut parts = name.split('_');
            let pid = match (parts.next(), parts.next()) {
                (Some("pid"), Some(p)) => p.parse::<u32>().ok(),
                _ => None,
            };
            let ty = name.rsplit_once("engtype_").map(|(_, t)| t.to_string());
            if let (Some(pid), Some(ty)) = (pid, ty) {
                *per.entry((pid, ty)).or_default() += v;
            }
        }
        let mut out: std::collections::HashMap<u32, f64> = Default::default();
        for ((pid, _), v) in per {
            let e = out.entry(pid).or_default();
            *e = e.max(v.min(100.0));
        }
        out
    }
}

impl Drop for GpuByProcess {
    fn drop(&mut self) {
        // SAFETY: closes the query opened in `open`, once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "timing, prints numbers"]
    fn sample_cost() {
        let c = Counters::open().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let t = std::time::Instant::now();
        for _ in 0..10 {
            let _ = c.sample();
        }
        eprintln!(
            "Counters::sample: {:.1} ms each",
            t.elapsed().as_secs_f64() * 100.0
        );
        let p = std::time::Instant::now();
        for _ in 0..10 {
            let _ = crate::procs::system_times();
            let _ = crate::procs::memory();
        }
        eprintln!(
            "system_times + memory: {:.3} ms each",
            p.elapsed().as_secs_f64() * 100.0
        );
    }

    #[test]
    fn counters_read() {
        let c = Counters::open().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let s = c.sample();
        assert!(!s.cores.is_empty(), "no per-core data");
        assert!(s.cores.iter().all(|v| (0.0..=100.0).contains(v)));
        assert!(s.disk_read >= 0.0 && s.network >= 0.0);
    }
}
