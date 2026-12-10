//! Windows' File History: whether it is on (read only).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/fhcfg/nn-fhcfg-ifhconfigmgr>
//!
//! Needs COM on the calling thread, which should be a worker.

use windows::Win32::Storage::FileHistory::{
    FH_STATUS_DISABLED, FH_STATUS_DISABLED_BY_GP, FH_STATUS_ENABLED, FH_TARGET_NAME, FH_TARGET_URL,
    FhConfigMgr, IFhConfigMgr,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    /// Never set up.
    Never,
    Off,
    /// On, and where it keeps its copies, as far as Windows says.
    On(String),
    /// Windows doesn't say.
    Unknown,
}

pub fn state() -> State {
    // SAFETY: COM is initialized on this thread (the module's contract); live interfaces,
    // which only read here.
    unsafe {
        let m: crate::Result<IFhConfigMgr> =
            CoCreateInstance(&FhConfigMgr, None, CLSCTX_INPROC_SERVER);
        let Ok(m) = m else {
            return State::Unknown;
        };
        // "The configuration is not found": it was never set up.
        if m.LoadConfiguration().is_err() {
            return State::Never;
        }
        match m.GetBackupStatus() {
            Ok(s) if s == FH_STATUS_ENABLED => {
                let to = m.GetDefaultTarget().ok().map(|t| {
                    let get = |what| match t.GetStringProperty(what) {
                        Ok(b) => String::from_utf16_lossy(&b),
                        Err(_) => String::new(),
                    };
                    let (name, url) = (get(FH_TARGET_NAME), get(FH_TARGET_URL));
                    format!("{name} {url}").trim().to_string()
                });
                State::On(to.unwrap_or_default())
            }
            Ok(s) if s == FH_STATUS_DISABLED || s == FH_STATUS_DISABLED_BY_GP => State::Off,
            _ => State::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_state() {
        let _com = crate::com::init_mta().unwrap();
        println!("{:?}", super::state());
    }
}
