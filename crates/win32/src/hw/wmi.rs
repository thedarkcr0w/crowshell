//! WMI queries (Microsoft Learn: "Example: Getting WMI data from the local computer"). Slow
//! (tens to hundreds of milliseconds): worker threads only, with COM initialized on them.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{
    VARIANT, VT_BOOL, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_R4, VT_R8, VT_UI1, VT_UI2, VT_UI4,
    VariantClear,
};
use windows::Win32::System::Wmi::{
    IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};
use windows::core::{BSTR, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Text(String),
    Number(f64),
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            // 64-bit integers arrive as text.
            Value::Text(t) => t.parse().ok(),
            Value::None => None,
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
                out.push(
                    names
                        .iter()
                        .map(|n| {
                            let mut v = VARIANT::default();
                            if row.Get(PCWSTR(n.as_ptr()), 0, &mut v, None, None).is_err() {
                                return Value::None;
                            }
                            let value = read(&v);
                            let _ = VariantClear(&mut v);
                            value
                        })
                        .collect(),
                );
            }
        }
        Ok(out)
    }
}

/// # Safety
/// `v` must be an initialized VARIANT.
pub(crate) unsafe fn read(v: &VARIANT) -> Value {
    // SAFETY: the member read is the one `vt` names.
    unsafe {
        let a = &v.Anonymous.Anonymous;
        let x = &a.Anonymous;
        match a.vt {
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
}
