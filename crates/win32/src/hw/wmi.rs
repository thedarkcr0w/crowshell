//! WMI queries (Microsoft Learn: "Example: Getting WMI data from the local computer"). Slow
//! (tens to hundreds of milliseconds): worker threads only, with COM initialized on them.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayPutElement,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_R4, VT_R8, VT_UI1,
    VT_UI2, VT_UI4, VariantClear,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};
use windows::core::{BSTR, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Text(String),
    Number(f64),
    /// Several values; numbers as text.
    List(Vec<String>),
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            // 64-bit integers arrive as text.
            Value::Text(t) => t.parse().ok(),
            Value::None | Value::List(_) => None,
        }
    }

    pub fn yes(&self) -> Option<bool> {
        self.number().map(|n| n != 0.0)
    }

    /// Several values; none when there are none.
    pub fn list(&self) -> &[String] {
        match self {
            Value::List(v) => v,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

// The services' security settings (rpcdce.h): NTLM, no authorization service.
const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
/// How long to wait for each row. A provider that never answers must not hold the worker.
const ROW_MS: i32 = 4000;

/// What a method is told.
pub enum Arg<'a> {
    Text(&'a str),
    Texts(&'a [&'a str]),
    Number(i32),
    Yes(bool),
}

/// What a method answered.
pub struct Answer(Option<IWbemClassObject>);

impl Answer {
    pub fn get(&self, name: &str) -> Value {
        let name = crate::wide(name);
        match &self.0 {
            // SAFETY: a live object and a NUL-terminated name.
            Some(o) => unsafe { property(o, &name) },
            None => Value::None,
        }
    }

    /// `ReturnValue`, which is 0 when the method did what it should.
    pub fn code(&self) -> u32 {
        // Error codes may arrive as negative numbers.
        let n = self.get("ReturnValue").number();
        n.map_or(0, |n| n as i64 as u32)
    }

    /// The method did what it should.
    pub fn ok(self) -> crate::Result<Self> {
        match self.code() {
            0 => Ok(self),
            // Some methods return Windows' error codes, others HRESULTs.
            n if n <= 0xFFFF => Err(windows::Win32::Foundation::WIN32_ERROR(n)
                .to_hresult()
                .into()),
            n => Err(windows::core::HRESULT(n as i32).into()),
        }
    }
}

/// `text` as it goes inside the quotes of a WQL query or an object's path.
pub fn quoted(text: &str) -> String {
    text.replace('\\', r"\\").replace('"', "\\\"")
}

/// A connection to one namespace. Not `Send`: it stays on the thread that made it.
pub struct Wmi(pub(crate) IWbemServices);

impl Wmi {
    /// Connects to a namespace such as `root\cimv2`; an error when it does not exist.
    pub fn connect(namespace: &str) -> crate::Result<Self> {
        // SAFETY: COM is initialized on this thread (documented requirement); interfaces are
        // released on drop; every string outlives its call.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let empty = BSTR::new();
            let services = locator.ConnectServer(
                &BSTR::from(namespace),
                &empty,
                &empty,
                &empty,
                0,
                &empty,
                None,
            )?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Self(services))
        }
    }

    /// Runs a WQL query; one row per result with the value of each property asked for.
    pub fn query(&self, wql: &str, props: &[&str]) -> crate::Result<Vec<Vec<Value>>> {
        let names: Vec<Vec<u16>> = props.iter().map(|p| crate::wide(p)).collect();
        let mut out = Vec::new();
        // SAFETY: live services on their own thread; rows are released on drop; each VARIANT is
        // read by its own type and cleared once.
        unsafe {
            let rows = self.0.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )?;
            loop {
                let mut row = [None];
                let mut got = 0u32;
                let hr = rows.Next(ROW_MS, &mut row, &mut got);
                if hr.is_err() {
                    return Err(hr.into());
                }
                let Some(row) = row[0].take().filter(|_| got > 0) else {
                    break;
                };
                out.push(names.iter().map(|n| property(&row, n)).collect());
            }
        }
        Ok(out)
    }

    /// Calls a method of `class`, on the object at `path` (the class's name for a method of
    /// the class itself), and waits for it.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemservices-execmethod>
    pub fn call(
        &self,
        class: &str,
        path: &str,
        method: &str,
        args: &[(&str, Arg<'_>)],
    ) -> crate::Result<Answer> {
        let name = crate::wide(method);
        // SAFETY: live services on their own thread; objects are released on drop; every
        // string and VARIANT outlives its call.
        unsafe {
            let mut of = None;
            self.0.GetObject(
                &BSTR::from(class),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut of),
                None,
            )?;
            let of = of.ok_or_else(crate::Error::empty)?;
            let (mut takes, mut gives) = (None, None);
            of.GetMethod(PCWSTR(name.as_ptr()), 0, &mut takes, &mut gives)?;
            let mut told = None;
            if let Some(takes) = takes.filter(|_| !args.is_empty()) {
                let t = takes.SpawnInstance(0)?;
                for (name, a) in args {
                    let name = crate::wide(name);
                    t.Put(PCWSTR(name.as_ptr()), 0, &variant(a)?, 0)?;
                }
                told = Some(t);
            }
            let mut out = None;
            self.0.ExecMethod(
                &BSTR::from(path),
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                told.as_ref(),
                Some(&mut out),
                None,
            )?;
            Ok(Answer(out))
        }
    }
}

/// # Safety
/// `name` ends in a NUL.
unsafe fn property(o: &IWbemClassObject, name: &[u16]) -> Value {
    let mut v = VARIANT::default();
    // SAFETY: as promised; the VARIANT is read by its own type and cleared once.
    unsafe {
        if o.Get(PCWSTR(name.as_ptr()), 0, &mut v, None, None).is_err() {
            return Value::None;
        }
        let value = read(&v);
        let _ = VariantClear(&mut v);
        value
    }
}

fn variant(a: &Arg<'_>) -> crate::Result<VARIANT> {
    Ok(match a {
        Arg::Text(t) => VARIANT::from(BSTR::from(*t)),
        Arg::Number(n) => VARIANT::from(*n),
        Arg::Yes(b) => VARIANT::from(*b),
        Arg::Texts(list) => {
            let mut v = VARIANT::default();
            // SAFETY: an array of as many strings as are put into it (which copies them); the
            // VARIANT, empty until here, owns it from then on and destroys it when dropped.
            unsafe {
                let array = SafeArrayCreateVector(VT_BSTR, 0, list.len() as u32);
                if array.is_null() {
                    return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
                }
                let x = &mut *v.Anonymous.Anonymous;
                x.vt = VARENUM(VT_ARRAY.0 | VT_BSTR.0);
                x.Anonymous.parray = array;
                for (i, t) in list.iter().enumerate() {
                    let t = BSTR::from(*t);
                    SafeArrayPutElement(array, &(i as i32), t.as_ptr().cast())?;
                }
            }
            v
        }
    })
}

/// What is in the array of a VARIANT of type `VT_ARRAY | of`.
///
/// # Safety
/// `array` is such a VARIANT's.
unsafe fn read_array(
    array: *const windows::Win32::System::Com::SAFEARRAY,
    of: VARENUM,
) -> Vec<String> {
    let mut out = Vec::new();
    if array.is_null() {
        return out;
    }
    // SAFETY: indexes within the array's bounds; each element is read into a place of its
    // type or bigger (strings are copies, freed on drop).
    unsafe {
        let bounds = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1));
        let (Ok(first), Ok(last)) = bounds else {
            return out;
        };
        for i in first..=last {
            if of == VT_BSTR {
                let mut t = BSTR::new();
                if SafeArrayGetElement(array, &i, (&raw mut t).cast()).is_ok() {
                    out.push(String::from_utf16_lossy(&t));
                }
                continue;
            }
            // The low bytes are the number, whatever its size; a VARIANT would fit.
            let mut n = [0u64; 4];
            if SafeArrayGetElement(array, &i, n.as_mut_ptr().cast()).is_ok() {
                out.push(match of {
                    VT_I4 => (n[0] as u32 as i32).to_string(),
                    _ => n[0].to_string(),
                });
            }
        }
    }
    out
}

/// # Safety
/// `v` must be an initialized VARIANT.
pub(crate) unsafe fn read(v: &VARIANT) -> Value {
    // SAFETY: the member read is the one `vt` names.
    unsafe {
        let a = &v.Anonymous.Anonymous;
        let x = &a.Anonymous;
        match a.vt {
            t if t.0 & VT_ARRAY.0 != 0 => {
                Value::List(read_array(x.parray, VARENUM(t.0 & !VT_ARRAY.0)))
            }
            VT_BSTR => Value::Text(String::from_utf16_lossy(&x.bstrVal)),
            VT_R8 => Value::Number(x.dblVal),
            VT_R4 => Value::Number(x.fltVal as f64),
            VT_I4 => Value::Number(x.lVal as f64),
            VT_UI4 => Value::Number(x.ulVal as f64),
            VT_I2 => Value::Number(x.iVal as f64),
            VT_UI2 => Value::Number(x.uiVal as f64),
            VT_I1 | VT_UI1 => Value::Number(x.bVal as f64),
            VT_BOOL => Value::Number(x.boolVal.as_bool() as u8 as f64),
            _ => Value::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_this_pc_and_refuses_an_unknown_namespace() {
        let _com = crate::com::init_mta().unwrap();
        let w = Wmi::connect(r"root\cimv2").unwrap();
        let r = w
            .query(
                "SELECT Caption, ProductType FROM Win32_OperatingSystem",
                &["Caption", "ProductType"],
            )
            .unwrap();
        assert!(r[0][0].text().is_some_and(|t| t.contains("Windows")));
        assert!(r[0][1].number().is_some());
        assert!(Wmi::connect(r"root\NoSuchNamespace").is_err());
    }

    /// Methods that only tell something.
    #[test]
    fn asks_and_reads_lists() {
        let _com = crate::com::init_mta().unwrap();
        let w = Wmi::connect(r"root\default").unwrap();
        let ask = |key: &str| {
            let args = [("sSubKeyName", Arg::Text(key))];
            w.call("StdRegProv", "StdRegProv", "EnumKey", &args)
                .and_then(Answer::ok)
        };
        let names = ask(r"SOFTWARE\Microsoft").unwrap().get("sNames");
        assert!(names.list().iter().any(|n| n == "Windows"));
        let missing = windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult();
        assert_eq!(ask("no such key").err().map(|e| e.code()), Some(missing));
        // What is put in comes out.
        let v = variant(&Arg::Texts(&["a", "b c"])).unwrap();
        // SAFETY: an initialized VARIANT.
        let back = unsafe { read(&v) };
        assert_eq!(back.list(), ["a", "b c"]);
    }

    #[test]
    fn quotes_paths() {
        assert_eq!(quoted(r"\\?\Volume{1}\"), r"\\\\?\\Volume{1}\\");
        assert_eq!(quoted("a\"b"), "a\\\"b");
    }
}
