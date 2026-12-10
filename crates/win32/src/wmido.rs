//! Changing things through WMI: an object's properties, and calling methods
//! ([`crate::hw::wmi`] reads). Slow: worker threads only, with COM initialized on them.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wmisdk/calling-a-provider-method>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemservices-execmethod>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemclassobject-put>

use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, WBEM_FLAG_UPDATE_ONLY, WBEM_GENERIC_FLAG_TYPE,
};
use windows::core::{BSTR, PCWSTR};

use crate::hw::wmi::{Value, Wmi, read};

/// A property's new value, or what a method is given.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg<'a> {
    Text(&'a str),
    Number(i32),
    Flag(bool),
}

impl Arg<'_> {
    fn variant(&self) -> VARIANT {
        match self {
            Arg::Text(t) => VARIANT::from(BSTR::from(*t)),
            Arg::Number(n) => VARIANT::from(*n),
            Arg::Flag(f) => VARIANT::from(*f),
        }
    }
}

fn put(to: &IWbemClassObject, name: &str, v: &Arg<'_>) -> crate::Result<()> {
    let name = crate::wide(name);
    let v = v.variant();
    // SAFETY: a live object, a NUL-terminated name and an initialized variant, which is
    // copied. Type 0: the property's own.
    unsafe { to.Put(PCWSTR(name.as_ptr()), 0, &v, 0) }
}

impl Wmi {
    fn object(&self, path: &str) -> crate::Result<IWbemClassObject> {
        let mut found = None;
        // SAFETY: live services; the out-pointer outlives the call.
        unsafe {
            self.0.GetObject(
                &BSTR::from(path),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut found),
                None,
            )?;
        }
        found.ok_or_else(crate::Error::empty)
    }

    /// Changes properties of the object at `path` (its `__PATH`).
    pub fn change(&self, path: &str, props: &[(&str, Arg<'_>)]) -> crate::Result<()> {
        let o = self.object(path)?;
        for (name, v) in props {
            put(&o, name, v)?;
        }
        let flags = WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0);
        // SAFETY: live services and object.
        unsafe { self.0.PutInstance(&o, flags, None, None) }
    }

    /// Calls a method of a class, or of the object at a path: what it returns.
    pub fn run_method(
        &self,
        path: &str,
        method: &str,
        args: &[(&str, Arg<'_>)],
    ) -> crate::Result<Option<u32>> {
        // The class says what its methods take.
        let about = self.object(path.split('.').next().unwrap_or(path))?;
        let name = crate::wide(method);
        let (mut takes, mut gives) = (None, None);
        // SAFETY: a live class; the out-pointers outlive the call.
        unsafe { about.GetMethod(PCWSTR(name.as_ptr()), 0, &mut takes, &mut gives)? };
        let takes: Option<IWbemClassObject> = takes;
        let given = match takes {
            // SAFETY: a live class of arguments.
            Some(t) => Some(unsafe { t.SpawnInstance(0)? }),
            None => None,
        };
        if let Some(given) = &given {
            for (name, v) in args {
                put(given, name, v)?;
            }
        }
        let mut out = None;
        // SAFETY: live services and arguments; the out-pointer outlives the call.
        unsafe {
            self.0.ExecMethod(
                &BSTR::from(path),
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                given.as_ref(),
                Some(&mut out),
                None,
            )?;
        }
        let out: Option<IWbemClassObject> = out;
        let Some(out) = out else {
            return Ok(None);
        };
        let name = crate::wide("ReturnValue");
        let mut v = VARIANT::default();
        // SAFETY: a live object, which fills the variant in; a number owns nothing.
        let value = unsafe {
            out.Get(PCWSTR(name.as_ptr()), 0, &mut v, None, None)?;
            read(&v)
        };
        Ok(match value {
            Value::Number(n) => Some(n as i64 as u32),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A method that only tells: the registry provider's `CheckAccess` of a public key.
    #[test]
    fn calls_a_method() {
        let _com = crate::com::init_mta().unwrap();
        let w = Wmi::connect(r"root\default").unwrap();
        let args = [
            ("sSubKeyName", Arg::Text("Software")),
            ("uRequired", Arg::Number(1)),
        ];
        assert_eq!(
            w.run_method("StdRegProv", "CheckAccess", &args).unwrap(),
            Some(0)
        );
        let args = [("sSubKeyName", Arg::Text("No such key at all"))];
        assert_eq!(
            w.run_method("StdRegProv", "CheckAccess", &args).unwrap(),
            Some(2)
        );
        assert!(w.run_method("StdRegProv", "NoSuchMethod", &[]).is_err());
    }
}
