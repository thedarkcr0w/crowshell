//! Talking to a HID device: its output and input reports, and its feature reports. Mice,
//! keyboards and headsets are asked how full they are and are set up this way.
//!
//! Devices are opened shared, so the program of the maker of a device goes on working next to
//! us; its answers come to us too, and ours to it. Everything waits for the device, with an end
//! to it: never from a window's thread. What Windows keeps for itself (the collections that
//! move the pointer and type) opens for feature reports only.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/obtaining-hid-reports>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/sending-hid-reports>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidclass/ni-hidclass-ioctl_hid_get_feature>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidclass/ni-hidclass-ioctl_hid_set_feature>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func>

use std::ffi::c_void;
use std::time::Duration;

use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
    PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{
    CloseHandle, E_FAIL, ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED,
    ERROR_TIMEOUT, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};
use windows::core::PCWSTR;

use crate::{Error, Result};

/// `HID_OUT_CTL_CODE(100)` and `HID_IN_CTL_CODE(100)` of hidclass.h.
const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;

/// A device that takes longer than this is not going to.
const PATIENCE: Duration = Duration::from_secs(2);

/// A handle of ours; closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: closes our handle once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// An open device; closed when dropped.
pub struct Channel {
    file: Owned,
    /// Lengths in bytes of input, output and feature reports, with the report id.
    sizes: (usize, usize, usize),
}

// SAFETY: a file handle may be used from any thread, and from several at once.
unsafe impl Send for Channel {}
// SAFETY: as above; every request has an OVERLAPPED and an event of its own.
unsafe impl Sync for Channel {}

/// Something a device was asked for. The memory stays where it is while Windows has it.
struct Request<'a> {
    of: &'a Channel,
    state: Box<OVERLAPPED>,
    done: Owned,
    buffer: Vec<u8>,
    pending: bool,
}

impl<'a> Request<'a> {
    fn new(of: &'a Channel, buffer: Vec<u8>) -> Result<Self> {
        // SAFETY: an event of our own, closed by `Owned`.
        let done = Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?);
        let state = Box::new(OVERLAPPED {
            hEvent: done.0,
            ..Default::default()
        });
        Ok(Self {
            of,
            state,
            done,
            buffer,
            pending: false,
        })
    }

    /// Notes how starting it went.
    fn started(&mut self, r: windows::core::Result<()>) -> Result<()> {
        match r {
            Err(e) if e.code() != ERROR_IO_PENDING.to_hresult() => Err(e),
            _ => {
                self.pending = true;
                Ok(())
            }
        }
    }

    fn read(&mut self) -> Result<()> {
        // SAFETY: the buffer and the OVERLAPPED live until the request has ended (`end`, which
        // drop calls too), and nothing else touches them until then.
        let r = unsafe {
            ReadFile(
                self.of.file.0,
                Some(&mut self.buffer),
                None,
                Some(&mut *self.state),
            )
        };
        self.started(r)
    }

    fn write(&mut self) -> Result<()> {
        // SAFETY: as in `read`.
        let r = unsafe {
            WriteFile(
                self.of.file.0,
                Some(&self.buffer),
                None,
                Some(&mut *self.state),
            )
        };
        self.started(r)
    }

    /// A feature report, which is in the buffer, or comes there.
    fn feature(&mut self, code: u32) -> Result<()> {
        let at = self.buffer.as_mut_ptr().cast::<c_void>();
        let len = self.buffer.len() as u32;
        let get = code == IOCTL_HID_GET_FEATURE;
        // SAFETY: as in `read`. Setting takes the report as input; getting takes the report's
        // id and room for it as output, which is the same buffer.
        let r = unsafe {
            DeviceIoControl(
                self.of.file.0,
                code,
                Some(at.cast_const()),
                len,
                get.then_some(at),
                if get { len } else { 0 },
                None,
                Some(&mut *self.state),
            )
        };
        self.started(r)
    }

    /// Waits for its end, or takes it back; the bytes that came, `None` when nothing did.
    fn end(&mut self, take_back: bool) -> Result<Option<usize>> {
        if !self.pending {
            return Ok(None);
        }
        if take_back {
            // SAFETY: this request of ours. It may have ended already, which is all right.
            let _ = unsafe { CancelIoEx(self.of.file.0, Some(&*self.state)) };
        }
        let mut n = 0;
        // SAFETY: waits until Windows is done with the buffer and the OVERLAPPED.
        let r = unsafe { GetOverlappedResult(self.of.file.0, &*self.state, &mut n, true) };
        self.pending = false;
        match r {
            Ok(()) => Ok(Some(n as usize)),
            Err(e) if e.code() == ERROR_OPERATION_ABORTED.to_hresult() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Waits at most so long.
    fn finish(&mut self, time: Duration) -> Result<usize> {
        let first = wait(&[self.done.0], time)?;
        self.end(first.is_none())?
            .ok_or_else(|| Error::new(ERROR_TIMEOUT.to_hresult(), "the device doesn't answer"))
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        let _ = self.end(true);
    }
}

/// Which of the events is there first.
fn wait(events: &[HANDLE], time: Duration) -> Result<Option<usize>> {
    let ms = time.as_millis().min(60_000) as u32;
    // SAFETY: live event handles, fewer than 64.
    let w = unsafe { WaitForMultipleObjects(events, false, ms) };
    match w {
        WAIT_TIMEOUT => Ok(None),
        w if ((w.0 - WAIT_OBJECT_0.0) as usize) < events.len() => {
            Ok(Some((w.0 - WAIT_OBJECT_0.0) as usize))
        }
        _ => Err(Error::from_thread()),
    }
}

impl Channel {
    /// Opens a device by its path ([`crate::hid::Device`] has it).
    pub fn open(path: &str) -> Result<Self> {
        let p = crate::wide(path);
        let open = |access: u32| {
            // SAFETY: NUL-terminated path; the handle is ours (closed by drop).
            unsafe {
                CreateFileW(
                    PCWSTR(p.as_ptr()),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                )
            }
        };
        let file = Owned(open(GENERIC_READ.0 | GENERIC_WRITE.0).or_else(|_| open(0))?);
        let sizes = sizes(file.0).ok_or_else(Error::from_thread)?;
        Ok(Self { file, sizes })
    }

    /// Sends an output report, its id first (0 where a device has no ids). It is made as long
    /// as the device's reports are.
    pub fn write(&self, report: &[u8]) -> Result<()> {
        let mut r = Request::new(self, filled(report, self.sizes.1)?)?;
        r.write()?;
        r.finish(PATIENCE).map(|_| ())
    }

    /// The next input report, its id first; `None` when none comes in time. Windows keeps the
    /// last ones that came since the device was opened (32, unless it was told otherwise).
    pub fn read(&self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        Ok(read_any(&[self], timeout)?.pop().map(|(_, r)| r))
    }

    /// Sends a feature report, its id first, made as long as the device's are.
    pub fn set_feature(&self, report: &[u8]) -> Result<()> {
        let mut r = Request::new(self, filled(report, self.sizes.2)?)?;
        r.feature(IOCTL_HID_SET_FEATURE)?;
        r.finish(PATIENCE).map(|_| ())
    }

    /// Asks for feature report `id`: at most `len` bytes of it, the id first.
    pub fn get_feature(&self, id: u8, len: usize) -> Result<Vec<u8>> {
        let mut b = vec![0; len.max(self.sizes.2).max(1)];
        b[0] = id;
        let mut r = Request::new(self, b)?;
        r.feature(IOCTL_HID_GET_FEATURE)?;
        let n = r.finish(PATIENCE)?;
        // The id of a device without ids isn't counted among what came.
        let n = n + usize::from(id == 0 && n + 1 == self.sizes.2);
        let mut b = std::mem::take(&mut r.buffer);
        b.truncate(n.min(len));
        Ok(b)
    }

    /// Lengths of input, output and feature reports in bytes, with the id; 0: it has none.
    pub fn sizes(&self) -> (usize, usize, usize) {
        self.sizes
    }
}

/// A report as long as the device's are.
fn filled(report: &[u8], len: usize) -> Result<Vec<u8>> {
    if report.is_empty() || report.len() > len {
        return Err(Error::new(
            ERROR_INVALID_PARAMETER.to_hresult(),
            "not a report of this device",
        ));
    }
    let mut b = report.to_vec();
    b.resize(len, 0);
    Ok(b)
}

/// The next input report of one of several devices (with which one it is of), and what comes
/// with it; nothing when none comes in time.
pub fn read_any(of: &[&Channel], timeout: Duration) -> Result<Vec<(usize, Vec<u8>)>> {
    let mut requests = Vec::new();
    for c in of {
        let mut r = Request::new(c, vec![0; c.sizes.0])?;
        r.read()?;
        requests.push(r);
    }
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let events: Vec<HANDLE> = requests.iter().map(|r| r.done.0).collect();
    let first = wait(&events, timeout)?;
    let mut came = Vec::new();
    for (i, r) in requests.iter_mut().enumerate() {
        // One that comes while it is taken back counts too.
        if let Ok(Some(n)) = r.end(first != Some(i)) {
            let mut b = std::mem::take(&mut r.buffer);
            b.truncate(n);
            came.push((i, b));
        }
    }
    // The device was taken out: better an error than trying forever.
    match (first, came.is_empty()) {
        (Some(_), true) => Err(refused("the device doesn't answer")),
        _ => Ok(came),
    }
}

/// An error in words of our own.
pub fn refused(why: &str) -> Error {
    Error::new(E_FAIL, why)
}
fn sizes(file: HANDLE) -> Option<(usize, usize, usize)> {
    let mut data = PHIDP_PREPARSED_DATA::default();
    // SAFETY: a live handle and a local out-pointer; the data is freed below.
    if unsafe { HidD_GetPreparsedData(file, &mut data) } == 0 {
        return None;
    }
    let mut caps = HIDP_CAPS::default();
    // SAFETY: live preparsed data and a local out-pointer.
    let ok = unsafe { HidP_GetCaps(data, &mut caps) } == HIDP_STATUS_SUCCESS;
    // SAFETY: data from HidD_GetPreparsedData, freed once.
    unsafe { HidD_FreePreparsedData(data) };
    ok.then_some((
        caps.InputReportByteLength as usize,
        caps.OutputReportByteLength as usize,
        caps.FeatureReportByteLength as usize,
    ))
}

#[cfg(test)]
mod tests {
    use super::filled;

    #[test]
    fn reports_are_filled_up() {
        assert_eq!(filled(&[0x10, 1], 4).unwrap(), [0x10, 1, 0, 0]);
        assert!(filled(&[1, 2, 3], 2).is_err());
        assert!(filled(&[], 2).is_err());
    }
}
