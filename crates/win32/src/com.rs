//! The UI thread's COM apartment (spec §2: STA COM thread for shell operations). WIC, and
//! later the shell COM objects, need it.

use core::marker::PhantomData;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};

/// A single-threaded apartment on the current thread. Uninitializes on drop. Not `Send`:
/// it must be dropped on the thread that created it.
pub struct Apartment {
    _thread_bound: PhantomData<*const ()>,
}

pub fn init_sta() -> crate::Result<Apartment> {
    // SAFETY: no reserved pointer. Success (S_OK or S_FALSE) is paired with exactly one
    // CoUninitialize in Drop; failure (for example RPC_E_CHANGED_MODE) returns early and
    // must not be paired.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
    Ok(Apartment {
        _thread_bound: PhantomData,
    })
}

/// A multithreaded apartment on the current (worker) thread, for WinRT calls that block on
/// asynchronous results.
pub fn init_mta() -> crate::Result<Apartment> {
    // SAFETY: as in `init_sta`.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    Ok(Apartment {
        _thread_bound: PhantomData,
    })
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: pairs the successful CoInitializeEx above, on the same thread (!Send).
        unsafe { CoUninitialize() }
    }
}

/// An OLE apartment (single-threaded) on the current thread, as drag and drop needs
/// (`RegisterDragDrop` fails under a plain `CoInitializeEx`). Uninitializes on drop; not
/// `Send`.
/// <https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-oleinitialize>
pub struct OleApartment {
    _thread_bound: PhantomData<*const ()>,
}

pub fn init_ole() -> crate::Result<OleApartment> {
    // SAFETY: no reserved pointer. Success is paired with exactly one OleUninitialize in Drop
    // on the same thread; failure returns early unpaired.
    unsafe { windows::Win32::System::Ole::OleInitialize(None) }?;
    Ok(OleApartment {
        _thread_bound: PhantomData,
    })
}

impl Drop for OleApartment {
    fn drop(&mut self) {
        // SAFETY: pairs the successful OleInitialize above, on the same thread (!Send).
        unsafe { windows::Win32::System::Ole::OleUninitialize() }
    }
}
