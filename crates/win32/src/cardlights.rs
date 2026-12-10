//! The lighting chip of a graphics card, reached over the card's own I2C bus through NVIDIA's
//! user-mode driver (`nvapi64.dll`): no kernel driver, never the motherboard's SMBus.
//!
//! **What this can't do, on purpose.** There are chips on a graphics card's I2C bus that a
//! stray write can harm (the voltage controllers). So nothing here takes a bus address: the
//! only one it ever speaks to is [`LIGHTS`], only on a card whose PCI ids the caller names
//! exactly, only with the few commands of the ENE lighting chip ([`WRITES`], [`READS`]), and
//! there is no way to look for chips.
//!
//! Where the facts are from:
//! - `NV_I2C_INFO_V3`, `NvAPI_Initialize`, `NvAPI_EnumPhysicalGPUs`,
//!   `NvAPI_GPU_GetPCIIdentifiers` and their ids: NVIDIA's public headers, `nvapi.h`,
//!   `nvapi_lite_common.h` and `nvapi_interface.h` at <https://github.com/NVIDIA/nvapi>
//!   (reference: <https://docs.nvidia.com/nvapi/structNV__I2C__INFO__V3.html>).
//! - The documented `NvAPI_I2CRead` and `NvAPI_I2CWrite` only reach displays (DDC). The `Ex`
//!   forms reach the lights' port, and NVIDIA does not document them. Their ids and signatures
//!   agree in LibreHardwareMonitor (`Interop/NvApi.cs`: id, structure, third parameter; it
//!   reads the power chip of ASUS cards the same way, on port 1), falahati's NvAPIWrapper
//!   (`FunctionId.cs`), arcnmx's nvapi-rs (`sys/src/nvid.rs`) and OpenRGB
//!   (`i2c_smbus_nvapi.cpp`).
//! - Port 1 and the address 0x67: OpenRGB (`ENESMBusControllerDetect.cpp`) and SignalRGB's
//!   public plugins (`Asus_Ampere_Lovelace_GPU.js`). None of their code is here.
//! - <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>

use core::ffi::c_void;
use core::ptr;
use std::sync::OnceLock;

use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::w;

use crate::nvidia::sym;

/// The 7-bit address of the lighting chip.
const LIGHTS: u8 = 0x67;
/// The port of the card's I2C the lights are on.
const PORT: u8 = 1;
/// What the chip may be told: choose a register, write a byte, write a block.
const WRITES: [u8; 3] = [0x00, 0x01, 0x03];
/// What it may be asked: the byte in the register, and the 16 it is recognized by.
const READS: [core::ops::RangeInclusive<u8>; 2] = [0x81..=0x81, 0xA0..=0xAF];
/// "A data buffer size larger than 16 bytes may be rejected if a register address is
/// specified" (`nvapi.h`).
pub const LONGEST: usize = 16;

type Gpu = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type Initialize = unsafe extern "C" fn() -> i32;
type EnumGpus = unsafe extern "C" fn(*mut Gpu, *mut u32) -> i32;
type PciIds = unsafe extern "C" fn(Gpu, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type Transfer = unsafe extern "C" fn(Gpu, *mut I2cInfo, *mut u32) -> i32;

const INITIALIZE: u32 = 0x0150_E828;
const ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const GET_PCI_IDENTIFIERS: u32 = 0x2DDF_B66E;
const I2C_READ_EX: u32 = 0x4D7B_0709;
const I2C_WRITE_EX: u32 = 0x283A_C65A;

/// `NVAPI_MAX_PHYSICAL_GPUS`
const MOST_GPUS: usize = 64;

/// `NV_I2C_INFO_V3` (packed to 8 bytes, as `nvapi.h` has it).
#[repr(C)]
struct I2cInfo {
    version: u32,
    display_mask: u32,
    is_ddc_port: u8,
    /// Shifted left by one.
    device: u8,
    register: *mut u8,
    register_len: u32,
    data: *mut u8,
    len: u32,
    /// Deprecated: `NVAPI_I2C_SPEED_DEPRECATED`.
    speed: u32,
    /// `NVAPI_I2C_SPEED_DEFAULT`.
    speed_khz: u32,
    port: u8,
    port_set: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<I2cInfo>() == 64);
    assert!(core::mem::offset_of!(I2cInfo, device) == 9);
    assert!(core::mem::offset_of!(I2cInfo, register) == 16);
    assert!(core::mem::offset_of!(I2cInfo, data) == 32);
    assert!(core::mem::offset_of!(I2cInfo, port) == 52);
    assert!(core::mem::offset_of!(I2cInfo, port_set) == 56);
};

impl I2cInfo {
    fn new(register: &mut u8, data: &mut [u8]) -> Self {
        Self {
            // MAKE_NVAPI_VERSION(NV_I2C_INFO_V3, 3)
            version: size_of::<Self>() as u32 | 3 << 16,
            display_mask: 0,
            is_ddc_port: 0,
            device: LIGHTS << 1,
            register,
            register_len: 1,
            data: data.as_mut_ptr(),
            len: data.len() as u32,
            speed: 0xFFFF,
            speed_khz: 0,
            port: PORT,
            port_set: 1,
        }
    }
}

/// A graphics card, by its PCI ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardId {
    pub vendor: u16,
    pub device: u16,
    /// Who made the card, and which of theirs it is.
    pub subvendor: u16,
    pub subdevice: u16,
}

impl CardId {
    /// From the two numbers NVIDIA's driver and DXGI say it with: the vendor is in the lower
    /// half of each.
    pub fn new(device: u32, subsystem: u32) -> Self {
        Self {
            vendor: device as u16,
            device: (device >> 16) as u16,
            subvendor: subsystem as u16,
            subdevice: (subsystem >> 16) as u16,
        }
    }
}

const NVIDIA: u16 = 0x10DE;
const ASUS: u16 = 0x1043;

/// The cards of ASUS's that have the chip at that address: device, and the subdevices. Only
/// those on which OpenRGB's list (`pci_ids.h`, `ENESMBusControllerDetect.cpp`) and SignalRGB's
/// (`Asus_Ampere_Lovelace_GPU.js`) agree. Adding one needs two sources as well.
const CARDS: [(u16, &str, &[u16]); 8] = [
    // GeForce RTX 4090
    (0x2684, "ROG Strix", &[0x889C, 0x889D, 0x88C3, 0x88C4]),
    (0x2684, "TUF Gaming", &[0x889A, 0x889B, 0x88E2, 0x88E6]),
    // GeForce RTX 4080
    (
        0x2704,
        "ROG Strix",
        &[0x889F, 0x88BF, 0x88C0, 0x88C8, 0x88C9],
    ),
    (0x2704, "TUF Gaming", &[0x88A1, 0x88A2, 0x88CA, 0x88CB]),
    // GeForce RTX 4070 Ti
    (0x2782, "ROG Strix", &[0x88A7, 0x88E5]),
    (0x2782, "TUF Gaming", &[0x88A3, 0x88A4, 0x88DD]),
    // GeForce RTX 4070
    (0x2786, "TUF Gaming", &[0x88DE, 0x88DF, 0x88EC]),
    // GeForce RTX 4060 Ti
    (0x2803, "TUF Gaming", &[0x88F6]),
];

/// What series of ASUS's the card is, if it is one whose lights can be set.
pub fn known(id: CardId) -> Option<&'static str> {
    if (id.vendor, id.subvendor) != (NVIDIA, ASUS) {
        return None;
    }
    CARDS
        .iter()
        .find(|(device, _, subs)| *device == id.device && subs.contains(&id.subdevice))
        .map(|(_, series, _)| *series)
}

/// # Safety
/// `T` must be the function pointer type of the function with that id.
unsafe fn function<T: Copy>(query: Query, id: u32) -> Option<T> {
    const { assert!(size_of::<T>() == size_of::<*const c_void>()) };
    // SAFETY: `nvapi_QueryInterface` takes any id, and gives null for those it lacks.
    let f = unsafe { query(id) };
    // SAFETY: not null, as big as T, and the caller answers for the type.
    (!f.is_null()).then(|| unsafe { core::mem::transmute_copy::<_, T>(&f) })
}

/// The driver's functions; its library stays for the life of the process.
struct Driver {
    enum_gpus: EnumGpus,
    pci_ids: PciIds,
    read: Transfer,
    write: Transfer,
}

impl Driver {
    fn get() -> Result<&'static Self, String> {
        static DRIVER: OnceLock<Option<Driver>> = OnceLock::new();
        DRIVER
            .get_or_init(Self::load)
            .as_ref()
            .ok_or_else(|| "NVIDIA's driver doesn't offer it".to_string())
    }

    fn load() -> Option<Self> {
        // SAFETY: loads only System32\nvapi64.dll (the driver's), never from elsewhere.
        let lib = unsafe { LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok()?;
        // SAFETY: the types are those of nvapi.h, and for the two I2C functions those the
        // sources named at the top agree on.
        unsafe {
            let query: Query = sym(lib, b"nvapi_QueryInterface\0")?;
            let initialize: Initialize = function(query, INITIALIZE)?;
            let driver = Self {
                enum_gpus: function(query, ENUM_PHYSICAL_GPUS)?,
                pci_ids: function(query, GET_PCI_IDENTIFIERS)?,
                read: function(query, I2C_READ_EX)?,
                write: function(query, I2C_WRITE_EX)?,
            };
            (initialize() == 0).then_some(driver)
        }
    }

    /// The one card with exactly these ids.
    fn card(&self, id: CardId) -> Result<Gpu, String> {
        let mut gpus: [Gpu; MOST_GPUS] = [ptr::null_mut(); MOST_GPUS];
        let mut n = 0u32;
        // SAFETY: room for NVAPI_MAX_PHYSICAL_GPUS handles, and a local for their number.
        check(unsafe { (self.enum_gpus)(gpus.as_mut_ptr(), &mut n) })?;
        let mut found = None;
        for &gpu in &gpus[..(n as usize).min(MOST_GPUS)] {
            let (mut device, mut subsystem, mut revision, mut external) = (0, 0, 0, 0);
            // SAFETY: a handle the driver just gave, and locals for the answers.
            let r = unsafe {
                (self.pci_ids)(
                    gpu,
                    &mut device,
                    &mut subsystem,
                    &mut revision,
                    &mut external,
                )
            };
            if r == 0 && CardId::new(device, subsystem) == id {
                if found.is_some() {
                    return Err("there are two of this card, which isn't possible yet".into());
                }
                found = Some(gpu);
            }
        }
        found.ok_or_else(|| "NVIDIA's driver doesn't list the card".to_string())
    }
}

/// An `NvAPI_Status` in words.
fn check(status: i32) -> Result<(), String> {
    Err(match status {
        0 => return Ok(()),
        -3 | -104 => "NVIDIA's driver doesn't offer it".into(),
        -10 => "NVIDIA's driver was restarted".into(),
        -137 => "NVIDIA's driver only lets an administrator do it".into(),
        n => format!("the lighting chip doesn't answer (NVIDIA's driver says {n})"),
    })
}

fn may_read(command: u8) -> bool {
    READS.iter().any(|r| r.contains(&command))
}

fn may_write(command: u8, len: usize) -> bool {
    WRITES.contains(&command) && (1..=LONGEST).contains(&len)
}

/// The way to a card's lighting chip. Opening it sends nothing.
pub struct CardLights {
    driver: &'static Driver,
    gpu: Gpu,
}

impl CardLights {
    /// Only for cards that are [`known`] to have the chip at that address.
    pub fn open(id: CardId) -> Result<Self, String> {
        if known(id).is_none() {
            return Err("where this card's lights are is not known".into());
        }
        let driver = Driver::get()?;
        let gpu = driver.card(id)?;
        Ok(Self { driver, gpu })
    }

    pub fn read(&mut self, command: u8) -> Result<u8, String> {
        if !may_read(command) {
            return Err(format!("{command:#04x} is not read"));
        }
        let (mut register, mut data) = (command, [0u8; LONGEST]);
        let mut info = I2cInfo::new(&mut register, &mut data[..1]);
        // One number in some callers, two in others; what it is for is not documented.
        let mut unknown = [0u32; 4];
        // SAFETY: a handle of the driver's; the structure, and the buffers it points to, live
        // through the call, and are at least as long as it says.
        check(unsafe { (self.driver.read)(self.gpu, &mut info, unknown.as_mut_ptr()) })?;
        Ok(data[0])
    }

    pub fn write(&mut self, command: u8, data: &[u8]) -> Result<(), String> {
        if !may_write(command, data.len()) {
            return Err(format!("{command:#04x} is not written"));
        }
        let (mut register, mut buffer) = (command, [0u8; LONGEST]);
        let buffer = &mut buffer[..data.len()];
        buffer.copy_from_slice(data);
        let mut info = I2cInfo::new(&mut register, buffer);
        let mut unknown = [0u32; 4];
        // SAFETY: as above.
        check(unsafe { (self.driver.write)(self.gpu, &mut info, unknown.as_mut_ptr()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_as_the_driver_says_them() {
        let id = CardId::new(0x2684_10DE, 0x889C_1043);
        assert_eq!((id.vendor, id.device), (0x10DE, 0x2684));
        assert_eq!((id.subvendor, id.subdevice), (0x1043, 0x889C));
    }

    #[test]
    fn only_cards_that_are_known() {
        let id = CardId::new(0x2684_10DE, 0x889C_1043);
        assert_eq!(known(id), Some("ROG Strix"));
        for other in [
            CardId {
                vendor: 0x1002,
                ..id
            },
            // MSI's, NVIDIA's own, another of ASUS's, another chip.
            CardId {
                subvendor: 0x1462,
                ..id
            },
            CardId::new(0x2684_10DE, 0x165B_10DE),
            CardId {
                subdevice: 0x88F9,
                ..id
            },
            CardId {
                device: 0x2685,
                ..id
            },
        ] {
            assert_eq!(known(other), None);
            assert!(CardLights::open(other).is_err());
        }
        // No card twice.
        let mut all: Vec<_> = CARDS
            .iter()
            .flat_map(|(d, _, s)| s.iter().map(move |s| (*d, *s)))
            .collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    #[test]
    fn what_is_asked_for() {
        let (mut register, mut data) = (0x81, [0u8; 3]);
        let i = I2cInfo::new(&mut register, &mut data);
        assert_eq!(i.version, 0x0003_0040);
        assert_eq!((i.device, i.is_ddc_port, i.display_mask), (0xCE, 0, 0));
        assert_eq!((i.port, i.port_set), (1, 1));
        assert_eq!((i.register_len, i.len), (1, 3));
        assert_eq!((i.speed, i.speed_khz), (0xFFFF, 0));
        assert!(!i.register.is_null() && !i.data.is_null());
    }

    #[test]
    fn only_the_lighting_chips_commands() {
        let written: Vec<u8> = (0..=255).filter(|c| may_write(*c, 1)).collect();
        assert_eq!(written, [0x00, 0x01, 0x03]);
        let read: Vec<u8> = (0..=255).filter(|c| may_read(*c)).collect();
        assert_eq!((read.len(), read[0], read[16]), (17, 0x81, 0xAF));
        assert!(!may_write(0x03, 0) && may_write(0x03, 16) && !may_write(0x03, 17));
    }

    #[test]
    #[ignore = "needs an NVIDIA card; asks the driver which there are, nothing on the bus"]
    fn the_driver_offers_it() {
        let id = sysinfo_card().expect("a card whose lights are known");
        CardLights::open(id).map(|_| ()).unwrap();
    }

    fn sysinfo_card() -> Option<CardId> {
        crate::sysinfo::gpus()
            .iter()
            .map(|g| CardId::new(g.device, g.subsystem))
            .find(|id| known(*id).is_some())
    }

    #[test]
    fn trouble_in_words() {
        assert_eq!(check(0), Ok(()));
        assert!(check(-137).unwrap_err().contains("administrator"));
        assert!(check(-1).unwrap_err().contains("-1"));
    }
}
