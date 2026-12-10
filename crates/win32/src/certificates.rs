//! The certificates Windows keeps for the signed-in user: its own, and the authorities it
//! trusts. Read only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincrypt/nf-wincrypt-certopensystemstorew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincrypt/nf-wincrypt-certenumcertificatesinstore>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincrypt/nf-wincrypt-certgetnamestringw>

use windows::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_NAME_ISSUER_FLAG, CERT_NAME_SIMPLE_DISPLAY_TYPE, CertCloseStore,
    CertEnumCertificatesInStore, CertGetNameStringW, CertOpenSystemStoreW,
};
use windows::core::w;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    Personal,
    /// The authorities that are trusted.
    Roots,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub name: String,
    /// Who vouches for it.
    pub issuer: String,
    /// FILETIME (UTC) it is good until.
    pub until: u64,
}

impl Certificate {
    pub fn expired(&self, now: u64) -> bool {
        self.until < now
    }
}

/// # Safety
/// `c` is a live certificate.
unsafe fn name(c: *const CERT_CONTEXT, flags: u32) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: as promised; the binding passes the buffer's length.
    let n = unsafe {
        CertGetNameStringW(
            c,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            flags,
            None,
            Some(&mut buf),
        )
    };
    String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1).min(buf.len())])
}

/// What is in a store, what runs out first at first.
pub fn list(store: Store) -> crate::Result<Vec<Certificate>> {
    let mut v = Vec::new();
    // SAFETY: the store is ours and closed once; each certificate is freed by asking for the
    // one after it, and read before that; its details live as long as it does.
    unsafe {
        let of = match store {
            Store::Personal => w!("MY"),
            Store::Roots => w!("ROOT"),
        };
        let s = CertOpenSystemStoreW(None, of)?;
        let mut c: *mut CERT_CONTEXT = core::ptr::null_mut();
        loop {
            c = CertEnumCertificatesInStore(s, (!c.is_null()).then_some(c as *const _));
            if c.is_null() {
                break;
            }
            let info = (*c).pCertInfo;
            if info.is_null() {
                continue;
            }
            let until = (*info).NotAfter;
            v.push(Certificate {
                name: name(c, 0),
                issuer: name(c, CERT_NAME_ISSUER_FLAG),
                until: u64::from(until.dwHighDateTime) << 32 | u64::from(until.dwLowDateTime),
            });
        }
        let _ = CertCloseStore(Some(s), 0);
    }
    v.sort_by_key(|c| c.until);
    v.dedup();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Windows trusts Microsoft's own authority.
    #[test]
    fn reads_the_roots() {
        let v = list(Store::Roots).unwrap();
        assert!(v.iter().any(|c| c.name.contains("Microsoft Root")));
        assert!(v.windows(2).all(|w| w[0].until <= w[1].until));
        assert!(v.iter().all(|c| c.expired(u64::MAX)));
        assert!(list(Store::Personal).is_ok());
    }
}
