//! What it takes to read ZIP files with a password (WinZip's AES): a key from a password,
//! AES in counter mode, and the checksum that says the key was right. By Windows'
//! cryptography (CNG).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptderivekeypbkdf2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptencrypt>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptcreatehash>
//! - <https://learn.microsoft.com/en-us/windows/win32/seccng/cng-algorithm-pseudo-handles>

use windows::Win32::Security::Cryptography::{
    BCRYPT_AES_ECB_ALG_HANDLE, BCRYPT_FLAGS, BCRYPT_HASH_HANDLE,
    BCRYPT_HMAC_SHA1_ALG_HANDLE, BCRYPT_KEY_HANDLE, BCryptCreateHash, BCryptDeriveKeyPBKDF2,
    BCryptDestroyHash, BCryptDestroyKey, BCryptEncrypt, BCryptFinishHash,
    BCryptGenerateSymmetricKey, BCryptHashData,
};

/// Fills `out` with what a password makes (PBKDF2, HMAC-SHA1).
pub fn key_of(password: &[u8], salt: &[u8], rounds: u64, out: &mut [u8]) -> crate::Result<()> {
    // SAFETY: an algorithm that is always there; the binding passes every slice's length.
    unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA1_ALG_HANDLE,
            Some(password),
            Some(salt),
            rounds,
            out,
            0,
        )
    }
    .ok()
}

/// AES in counter mode, as ZIP files have it: what it does it also undoes.
pub struct Counter {
    key: BCRYPT_KEY_HANDLE,
    n: u64,
    stream: Vec<u8>,
    at: usize,
}

impl Counter {
    pub fn new(key: &[u8]) -> crate::Result<Self> {
        let mut h = BCRYPT_KEY_HANDLE::default();
        // SAFETY: as above; Windows allocates the key's object.
        unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_ECB_ALG_HANDLE, &mut h, None, key, 0) }
            .ok()?;
        Ok(Self {
            key: h,
            n: 0,
            stream: Vec::new(),
            at: 0,
        })
    }

    fn more(&mut self) -> crate::Result<()> {
        const BLOCKS: usize = 1024;
        let mut plain = vec![0u8; BLOCKS * 16];
        for b in plain.as_chunks_mut::<16>().0 {
            self.n += 1;
            b[..8].copy_from_slice(&self.n.to_le_bytes());
        }
        let mut out = vec![0u8; plain.len()];
        let mut n = 0;
        // SAFETY: a live key; whole blocks, so no padding; both buffers' lengths are passed.
        unsafe {
            BCryptEncrypt(
                self.key,
                Some(&plain),
                None,
                None,
                Some(&mut out),
                &mut n,
                BCRYPT_FLAGS(0),
            )
        }
        .ok()?;
        self.stream = out;
        self.at = 0;
        Ok(())
    }

    pub fn apply(&mut self, data: &mut [u8]) -> crate::Result<()> {
        for b in data {
            if self.at == self.stream.len() {
                self.more()?;
            }
            *b ^= self.stream[self.at];
            self.at += 1;
        }
        Ok(())
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // SAFETY: the key made in `new`, destroyed once.
        let _ = unsafe { BCryptDestroyKey(self.key) };
    }
}

/// A checksum only who has the key can make (HMAC-SHA1).
pub struct Seal(BCRYPT_HASH_HANDLE);

impl Seal {
    pub fn new(key: &[u8]) -> crate::Result<Self> {
        let mut h = BCRYPT_HASH_HANDLE::default();
        // SAFETY: as above.
        unsafe { BCryptCreateHash(BCRYPT_HMAC_SHA1_ALG_HANDLE, &mut h, None, Some(key), 0) }
            .ok()?;
        Ok(Self(h))
    }

    pub fn add(&mut self, data: &[u8]) -> crate::Result<()> {
        // SAFETY: a live hash; the slice's length is passed.
        unsafe { BCryptHashData(self.0, data, 0) }.ok()
    }

    pub fn finish(self) -> crate::Result<[u8; 20]> {
        let mut out = [0; 20];
        // SAFETY: a live hash, whose result is 20 bytes.
        unsafe { BCryptFinishHash(self.0, &mut out, 0) }.ok()?;
        Ok(out)
    }
}

impl Drop for Seal {
    fn drop(&mut self) {
        // SAFETY: the hash made in `new`, destroyed once.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn known_answers() {
        // RFC 6070.
        let mut k = [0; 20];
        key_of(b"password", b"salt", 2, &mut k).unwrap();
        assert_eq!(hex(&k), "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957");
    }

    #[test]
    fn a_counter_undoes_itself() {
        let text: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
        let mut t = text.clone();
        let mut a = Counter::new(&[7; 32]).unwrap();
        a.apply(&mut t[..33]).unwrap();
        a.apply(&mut t[33..]).unwrap();
        assert_ne!(t, text);
        Counter::new(&[7; 32]).unwrap().apply(&mut t).unwrap();
        assert_eq!(t, text);
        // RFC 2202.
        let mut s = Seal::new(b"Jefe").unwrap();
        s.add(b"what do ya want ").unwrap();
        s.add(b"for nothing?").unwrap();
        assert_eq!(
            hex(&s.finish().unwrap()),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
    }
}
