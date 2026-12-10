//! The temperature of a graphics adapter, from Windows' graphics kernel (what Task Manager
//! shows). Unlike the maker's own library (`nvidia`), it brings nothing into the process:
//! NVML takes 19 MB and cannot be unloaded again.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/nf-d3dkmthk-d3dkmtqueryadapterinfo>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata>
//!   (`Temperature` in tenths of a degree; needs a WDDM 2.4 driver)

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
    KMTQAITYPE_ADAPTERPERFDATA,
};
use windows::Win32::Foundation::LUID;

/// An open graphics adapter. Closed on drop.
pub struct Thermometer {
    adapter: u32,
}

impl Thermometer {
    /// The adapter `luid` (`sysinfo::Gpu::luid`); `None` when it reports no temperature.
    pub fn open(luid: i64) -> Option<Self> {
        let mut open = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: LUID {
                LowPart: luid as u32,
                HighPart: (luid >> 32) as i32,
            },
            hAdapter: 0,
        };
        // SAFETY: the structure outlives the call, which fills in the handle.
        unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.ok().ok()?;
        let t = Self {
            adapter: open.hAdapter,
        };
        t.celsius()?;
        Some(t)
    }

    /// Degrees Celsius now; `None` when the driver does not say.
    pub fn celsius(&self) -> Option<f32> {
        let data = self.ask()?;
        (data.Temperature > 0).then_some(data.Temperature as f32 / 10.0)
    }

    /// Turns of the fan in a minute; `None` when it stands still or the driver does not say.
    pub fn fan(&self) -> Option<u32> {
        Some(self.ask()?.FanRPM).filter(|n| (1..20_000).contains(n))
    }

    fn ask(&self) -> Option<D3DKMT_ADAPTER_PERFDATA> {
        let mut data = D3DKMT_ADAPTER_PERFDATA::default(); // the first adapter of a linked pair
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.adapter,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: (&raw mut data).cast(),
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        // SAFETY: a live adapter handle; `data` is the structure this query type documents, its
        // size is given, and it outlives the call.
        unsafe { D3DKMTQueryAdapterInfo(&mut query) }.ok().ok()?;
        Some(data)
    }
}

impl Drop for Thermometer {
    fn drop(&mut self) {
        let close = D3DKMT_CLOSEADAPTER {
            hAdapter: self.adapter,
        };
        // SAFETY: the handle opened in `open`, closed once.
        let _ = unsafe { D3DKMTCloseAdapter(&close) };
    }
}

#[cfg(test)]
mod tests {
    /// Reads only; machines without such an adapter (or driver) have nothing to check.
    #[test]
    fn temperatures_are_believable() {
        for g in crate::sysinfo::gpus() {
            if let Some(t) = super::Thermometer::open(g.luid) {
                let c = t.celsius().unwrap_or_default();
                assert!((5.0..120.0).contains(&c), "{}: {c} °C", g.name);
                println!("{}: {c} °C, fan {:?}", g.name, t.fan());
            }
        }
    }
}
