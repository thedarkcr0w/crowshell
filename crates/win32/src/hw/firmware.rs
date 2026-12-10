//! How the PC starts and protects itself: UEFI or BIOS, Secure Boot, the TPM, and whether the
//! processor's virtualization is on. Read only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfirmwaretype>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/tbs/nf-tbs-tbsi_getdeviceinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-isprocessorfeaturepresent>
//! - `HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State`, which Windows documents for
//!   checking Secure Boot without administrator rights

use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::{FIRMWARE_TYPE, GetFirmwareType};
use windows::Win32::System::Threading::{
    IsProcessorFeaturePresent, PF_SECOND_LEVEL_ADDRESS_TRANSLATION, PF_VIRT_FIRMWARE_ENABLED,
};
use windows::Win32::System::TpmBaseServices::Tbsi_GetDeviceInfo;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Firmware {
    /// UEFI (else the old BIOS); `None` when Windows does not know.
    pub uefi: Option<bool>,
    pub secure_boot: Option<bool>,
    /// The TPM's version ("2.0"); `None` without one.
    pub tpm: Option<&'static str>,
    /// Virtualization is on in the firmware. Reads false under a running hypervisor, which
    /// uses it (see `cpu::hypervisor`).
    pub virtualization: bool,
    pub slat: bool,
}

pub fn read() -> Firmware {
    let mut t = FIRMWARE_TYPE::default();
    // SAFETY: an out-pointer that outlives the call.
    let uefi = unsafe { GetFirmwareType(&mut t) }
        .is_ok()
        .then_some(t.0)
        .and_then(|v| match v {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        });
    let mut info = [0u32; 4]; // TPM_DEVICE_INFO: structure version, TPM version, interface, revision
    // SAFETY: a TPM_DEVICE_INFO with its size.
    let tpm =
        match unsafe { Tbsi_GetDeviceInfo(size_of_val(&info) as u32, info.as_mut_ptr().cast()) } {
            0 => match info[1] {
                1 => Some("1.2"),
                2 => Some("2.0"),
                _ => None,
            },
            _ => None,
        };
    // SAFETY: plain values.
    let has = |f| unsafe { IsProcessorFeaturePresent(f) }.as_bool();
    Firmware {
        uefi,
        secure_boot: crate::sysinfo::reg_dword(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\SecureBoot\State",
            "UEFISecureBootEnabled",
        )
        .map(|v| v != 0),
        tpm,
        virtualization: has(PF_VIRT_FIRMWARE_ENABLED),
        slat: has(PF_SECOND_LEVEL_ADDRESS_TRANSLATION),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_this_pc() {
        eprintln!("{:?}", super::read());
    }
}
