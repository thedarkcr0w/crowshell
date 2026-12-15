//! FFmpeg's DLLs, loaded when the first film is opened and never before: by their full path,
//! from `<the program's folder>\ffmpeg` (or `CROWSHELL_FFMPEG_DIR`; in a build of the
//! workspace, `vendor\ffmpeg\bin` beside it), never from the search path. Each function is
//! looked up by its name, and the versions are checked against those the bindings were made
//! from. No program imports them: the dock and the other programs never load them.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-getprocaddress>

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{HSTRING, PCSTR};

use super::sys::Api;

/// The DLLs in the order they need each other, with the major version each must have.
pub const DLLS: [(&str, u32); 6] = [
    ("avutil", 61),
    ("swresample", 7),
    ("swscale", 10),
    ("avcodec", 63),
    ("avformat", 63),
    ("avfilter", 12),
];

/// Makes the bindings' block of functions a table of pointers, [`Api`], filled in by name.
macro_rules! functions {
    ($(
        $(#[$meta:meta])*
        pub fn $name:ident ( $($arg:ident : $ty:ty),* $(,)? ) $(-> $ret:ty)? ;
    )*) => {
        /// FFmpeg's functions, as loaded.
        pub struct Api {
            $(pub $name: unsafe extern "C" fn($($ty),*) $(-> $ret)?,)*
        }

        impl Api {
            /// # Safety
            /// `find` returns the address of the C function of that name, or none.
            pub(super) unsafe fn load(
                find: impl Fn(&core::ffi::CStr) -> Option<unsafe extern "system" fn() -> isize>,
            ) -> Result<Self, &'static str> {
                Ok(Self {
                    $($name: {
                        let name = concat!(stringify!($name), "\0");
                        let c = core::ffi::CStr::from_bytes_with_nul(name.as_bytes())
                            .map_err(|_| stringify!($name))?;
                        let f = find(c).ok_or(stringify!($name))?;
                        // SAFETY: the function of that name in FFmpeg's DLL of the version
                        // the bindings were made from (checked by the caller), which has
                        // this signature; both are pointers to code of the same size.
                        unsafe {
                            core::mem::transmute::<
                                unsafe extern "system" fn() -> isize,
                                unsafe extern "C" fn($($ty),*) $(-> $ret)?,
                            >(f)
                        }
                    },)*
                })
            }
        }
    };
}
pub(super) use functions;

/// Why FFmpeg can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// A DLL is not there.
    NotFound { dll: String, folder: PathBuf },
    /// A DLL is there, of another version.
    WrongVersion {
        dll: String,
        found: u32,
        wanted: u32,
    },
    /// A function the bindings name is not in the DLLs.
    NoFunction(String),
}

impl core::fmt::Display for Missing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Missing::NotFound { dll, folder } => write!(
                f,
                "FFmpeg is missing: {dll} is not in {}. Install CrowShell again, or put \
                 FFmpeg 9.1's DLLs there.",
                folder.display()
            ),
            Missing::WrongVersion { dll, found, wanted } => write!(
                f,
                "FFmpeg is the wrong version: {dll} is {found}, Video needs {wanted} \
                 (FFmpeg 9.1)."
            ),
            Missing::NoFunction(name) => {
                write!(f, "FFmpeg is the wrong version: it has no {name}.")
            }
        }
    }
}

/// The folder the DLLs are taken from.
pub fn folder() -> PathBuf {
    if let Some(d) = std::env::var_os("CROWSHELL_FFMPEG_DIR") {
        return PathBuf::from(d);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let here = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let beside = here.join("ffmpeg");
    if beside.join("avcodec-63.dll").exists() {
        return beside;
    }
    // A build of the workspace (target\debug or target\release, also a test's deps): the
    // vendor folder of the checkout, which may be the main one of a worktree.
    let built = here
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "target"));
    if let Some(target) = built {
        for up in target.ancestors().skip(1) {
            let v = up.join("vendor").join("ffmpeg").join("bin");
            if v.join("avcodec-63.dll").exists() {
                return v;
            }
        }
    }
    beside
}

struct Loaded {
    api: Api,
}

// SAFETY: a table of function pointers into DLLs that are never unloaded.
unsafe impl Send for Loaded {}
// SAFETY: as above; nothing in it changes.
unsafe impl Sync for Loaded {}

static LOADED: OnceLock<Result<Loaded, Missing>> = OnceLock::new();

/// FFmpeg, loaded the first time it is asked for.
pub fn api() -> Result<&'static Api, Missing> {
    match LOADED.get_or_init(load) {
        Ok(l) => Ok(&l.api),
        Err(e) => Err(e.clone()),
    }
}

fn load() -> Result<Loaded, Missing> {
    let folder = folder();
    let mut modules: Vec<HMODULE> = Vec::new();
    for (name, major) in DLLS {
        let dll = format!("{name}-{major}.dll");
        let path = folder.join(&dll);
        if !path.is_file() {
            // Another version beside it says more than "missing".
            if let Some(found) = other_version(&folder, name) {
                return Err(Missing::WrongVersion {
                    dll: format!("{name}.dll"),
                    found,
                    wanted: major,
                });
            }
            return Err(Missing::NotFound { dll, folder });
        }
        // SAFETY: a full path; the flags keep the search to the DLL's own folder (for the
        // DLLs it needs) and System32. The module is never freed.
        let m = unsafe {
            LoadLibraryExW(
                &HSTRING::from(path.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        match m {
            Ok(m) => modules.push(m),
            Err(_) => return Err(Missing::NotFound { dll, folder }),
        }
    }
    let find = |name: &core::ffi::CStr| {
        modules.iter().find_map(|m| {
            // SAFETY: a live module and a string with its terminating zero.
            unsafe { GetProcAddress(*m, PCSTR(name.as_ptr().cast())) }
        })
    };
    // SAFETY: `find` looks names up in the DLLs just loaded, whose versions are checked
    // below before anything else is called.
    let api = unsafe { Api::load(find) }.map_err(|n| Missing::NoFunction(n.to_string()))?;
    // SAFETY: the version functions take nothing and only return a number.
    let versions = unsafe {
        [
            (api.avutil_version)(),
            (api.swresample_version)(),
            (api.swscale_version)(),
            (api.avcodec_version)(),
            (api.avformat_version)(),
            (api.avfilter_version)(),
        ]
    };
    for ((name, wanted), v) in DLLS.iter().zip(versions) {
        if v >> 16 != *wanted {
            return Err(Missing::WrongVersion {
                dll: format!("{name}.dll"),
                found: v >> 16,
                wanted: *wanted,
            });
        }
    }
    // SAFETY: plain calls without pointers.
    unsafe {
        (api.av_log_set_level)(if std::env::var_os("CROWSHELL_DEBUG").is_some() {
            32 // AV_LOG_INFO
        } else {
            -8 // AV_LOG_QUIET
        });
        (api.avformat_network_init)();
    }
    Ok(Loaded { api })
}

/// The version of a DLL of that name that is there instead.
fn other_version(folder: &Path, name: &str) -> Option<u32> {
    std::fs::read_dir(folder).ok()?.flatten().find_map(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        let rest = n.strip_prefix(&format!("{name}-"))?.strip_suffix(".dll")?;
        rest.parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("crow-ffmpeg-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(other_version(&dir, "avcodec"), None);
        std::fs::write(dir.join("avcodec-62.dll"), b"").unwrap();
        assert_eq!(other_version(&dir, "avcodec"), Some(62));
        let m = Missing::WrongVersion {
            dll: "avcodec.dll".into(),
            found: 62,
            wanted: 63,
        };
        assert!(m.to_string().contains("wrong version"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
