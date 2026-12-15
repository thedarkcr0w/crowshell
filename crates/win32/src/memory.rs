//! Where this process's memory is (`crowshell --measure`, `CROWSHELL_TRACE_START`), and giving
//! back what nothing needs any more.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-virtualquery>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsummary>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-getprocessheaps>

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{
    GetProcessHeaps, HEAP_SUMMARY, HeapSummary, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE,
    MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
    PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;

/// Has every heap of this process give back to Windows what is free in it (memory that was
/// used for a moment stays committed otherwise): after something large was drawn or read once.
/// <https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsetinformation>
/// (`HeapOptimizeResources`, Windows 8.1 and later)
pub fn give_back() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`, version 1 (`HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION`).
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    let how = Optimize {
        version: 1,
        flags: 0,
    };
    let mut heaps = [HANDLE::default(); 64];
    // SAFETY: the array is ours and its length is passed; each handle is one of this process's
    // heaps; the structure outlives the call that reads it, and its size is passed.
    unsafe {
        let n = (GetProcessHeaps(&mut heaps) as usize).min(heaps.len());
        for h in &heaps[..n] {
            let _ = HeapSetInformation(
                Some(*h),
                HeapOptimizeResources,
                Some((&raw const how).cast()),
                size_of::<Optimize>(),
            );
        }
    }
}

/// Processor cycles this process has used: for little, more telling than its times.
/// <https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryprocesscycletime>
pub fn cycles() -> u64 {
    let mut n = 0;
    // SAFETY: the pseudo-handle of this process; the out-pointer outlives the call.
    let _ = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut n) };
    n
}

/// GDI and USER objects of this process.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguiresources>
pub fn objects() -> (u32, u32) {
    // SAFETY: the pseudo-handle of this process; plain values.
    unsafe {
        (
            GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS),
            GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS),
        )
    }
}

/// This process's heaps together, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Heaps {
    pub count: usize,
    /// In use.
    pub used: u64,
    /// Set aside for use; the difference is room inside of it that nothing uses.
    pub committed: u64,
}

pub fn heaps() -> Heaps {
    let mut all = [HANDLE::default(); 64];
    // SAFETY: the slice says how much room there is.
    let n = unsafe { GetProcessHeaps(&mut all) } as usize;
    let mut h = Heaps::default();
    // More than there is room for: none were written.
    for heap in all.iter().take(if n <= all.len() { n } else { 0 }) {
        let mut s = HEAP_SUMMARY {
            cb: size_of::<HEAP_SUMMARY>() as u32,
            ..Default::default()
        };
        // SAFETY: one of this process's heaps (none of ours goes away, and Windows' own stay
        // while their libraries do); `s` has its size set and outlives the call.
        if unsafe { HeapSummary(*heap, 0, &mut s) }.as_bool() {
            h.count += 1;
            h.used += s.cbAllocated as u64;
            h.committed += s.cbCommitted as u64;
        }
    }
    h
}

/// What is committed, by kind, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Map {
    /// Programs and libraries: what of them can be written to (which counts as private, even
    /// before it is), and the rest (which is shared).
    pub images: usize,
    pub image_data: u64,
    pub image_shared: u64,
    /// Stacks: how many there are, and what of them was used.
    pub stacks: usize,
    pub stack: u64,
    /// Heaps, and what was asked of Windows in pages.
    pub private: u64,
    /// Files, and memory shared with other processes or with Windows.
    pub mapped: u64,
}

pub fn map() -> Map {
    let mut m = Map::default();
    let mut at = 0usize;
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let size = size_of::<MEMORY_BASIC_INFORMATION>();
    let (mut image, mut since) = (0usize, 0u64);
    let mut stack = 0usize;
    // SAFETY: only asks about addresses; `info` outlives the call and its size is right.
    while unsafe { VirtualQuery(Some(at as *const _), &mut info, size) } == size {
        let bytes = info.RegionSize as u64;
        let base = info.AllocationBase as usize;
        if info.State == MEM_COMMIT {
            let p = info.Protect;
            let writable = [
                PAGE_READWRITE,
                PAGE_WRITECOPY,
                PAGE_EXECUTE_READWRITE,
                PAGE_EXECUTE_WRITECOPY,
            ];
            if info.Type == MEM_IMAGE {
                if base != image {
                    image = base;
                    m.images += 1;
                }
                if writable.contains(&p) {
                    m.image_data += bytes;
                } else {
                    m.image_shared += bytes;
                }
            } else if info.Type == MEM_MAPPED {
                m.mapped += bytes;
            } else if info.Type == MEM_PRIVATE {
                // A stack grows down into the guard page under what it uses.
                if p.contains(PAGE_GUARD) {
                    if base != stack {
                        stack = base;
                        m.stacks += 1;
                    }
                    m.stack += bytes;
                } else if base == stack {
                    m.stack += bytes;
                } else {
                    m.private += bytes;
                }
            }
        }
        since += 1;
        match (info.BaseAddress as usize).checked_add(info.RegionSize) {
            Some(next) if next > at && since < 1_000_000 => at = next,
            _ => break,
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_used_shows() {
        let before = (heaps(), map());
        assert!(before.0.count > 0 && before.0.used > 0);
        assert!(before.0.committed >= before.0.used);
        let m = before.1;
        assert!(m.images > 3 && m.image_data > 0 && m.stacks > 0 && m.private > 0);
        // So much that what other tests do meanwhile doesn't matter.
        let big = std::hint::black_box(vec![1u8; 64 << 20]);
        assert!(heaps().used >= 64 << 20);
        drop(big);
    }
}
