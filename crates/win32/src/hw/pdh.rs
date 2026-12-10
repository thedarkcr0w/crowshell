//! Performance counters by path (Microsoft Learn: "Using the PDH Functions to Consume Counter
//! Data"). English names, so any display language works.

use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::PCWSTR;

const SUCCESS: u32 = 0;
/// `PDH_FMT_NOCAP100` (pdh.h): percentages above 100 (a boosting processor) are kept.
const NOCAP100: u32 = 0x8000;

fn format() -> PDH_FMT {
    PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100)
}

#[derive(Clone, Copy)]
pub struct Counter(PDH_HCOUNTER);

/// An open query; its counters close with it. Stays on the thread that made it.
pub struct Query(PDH_HQUERY);

impl Query {
    pub fn open() -> Option<Self> {
        let mut q = PDH_HQUERY::default();
        // SAFETY: live data; `q` outlives the call and is closed in Drop.
        (unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut q) } == SUCCESS).then_some(Self(q))
    }

    /// Adds a counter; `None` when this PC has no such counter.
    pub fn add(&self, path: &str) -> Option<Counter> {
        let path = crate::wide(path);
        let mut c = PDH_HCOUNTER::default();
        // SAFETY: live query; `path` is NUL-terminated; `c` outlives the call.
        let r = unsafe { PdhAddEnglishCounterW(self.0, PCWSTR(path.as_ptr()), 0, &mut c) };
        (r == SUCCESS).then_some(Counter(c))
    }

    /// Reads every counter now. Rates need two readings a moment apart.
    pub fn collect(&self) -> bool {
        // SAFETY: live query.
        unsafe { PdhCollectQueryData(self.0) == SUCCESS }
    }

    pub fn value(&self, c: Counter) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: a counter of this query; the union is read as a double only when the status
        // says the data is valid, as requested by the format.
        unsafe {
            (PdhGetFormattedCounterValue(c.0, format(), None, &mut v) == SUCCESS && v.CStatus <= 1)
                .then_some(v.Anonymous.doubleValue)
        }
    }

    /// (instance, value) of a wildcard counter; instances without a valid value are left out.
    pub fn array(&self, c: Counter) -> Vec<(String, f64)> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: a size query (no buffer).
        let r = unsafe { PdhGetFormattedCounterArrayW(c.0, format(), &mut size, &mut count, None) };
        if r != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // u64 storage keeps the item array aligned; names are stored after the items.
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        // SAFETY: `buf` holds at least `size` bytes, aligned for the item struct.
        let r = unsafe {
            PdhGetFormattedCounterArrayW(c.0, format(), &mut size, &mut count, Some(items))
        };
        if r != SUCCESS {
            return Vec::new();
        }
        // SAFETY: PDH wrote `count` items at the start of `buf`; each name points into `buf`;
        // values are doubles as requested.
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
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: closes the query opened in `open`, once.
        unsafe { PdhCloseQuery(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_counter_and_refuses_an_unknown_one() {
        let q = Query::open().unwrap();
        assert!(q.add(r"\No such object\No such counter").is_none());
        let c = q.add(r"\System\Processes").unwrap();
        assert!(q.collect());
        assert!(q.value(c).is_some_and(|v| v > 1.0));
    }
}
