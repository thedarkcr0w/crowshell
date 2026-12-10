//! Something large that is seldom wanted, out of memory: in a temporary file that is gone when
//! it is dropped, or when the process ends, however it does. What is in the file is of no use
//! to anyone: it is encrypted with a key that is nowhere but here.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//!   (`FILE_FLAG_DELETE_ON_CLOSE`; `FILE_ATTRIBUTE_TEMPORARY`: Windows writes it to the disk
//!   only when it needs the memory)

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
};

use crate::child::secret;
use crate::cipher::Counter;

pub struct Spilled {
    file: File,
    len: usize,
    key: [u8; 32],
}

impl Spilled {
    /// Puts it into a file.
    pub fn put(data: &[u8]) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("crowshell-{}-{n}.tmp", std::process::id());
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .attributes(FILE_ATTRIBUTE_TEMPORARY.0 | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0)
            .open(std::env::temp_dir().join(name))?;
        let mut key = [0u8; 32];
        key.copy_from_slice(&secret().as_bytes()[..32]);
        let mut coded = data.to_vec();
        code(&key, &mut coded)?;
        file.write_all(&coded)?;
        Ok(Self {
            file,
            len: data.len(),
            key,
        })
    }

    pub fn get(&self) -> io::Result<Vec<u8>> {
        let mut data = vec![0u8; self.len];
        let mut got = 0;
        while got < data.len() {
            match self.file.seek_read(&mut data[got..], got as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => got += n,
            }
        }
        code(&self.key, &mut data)?;
        Ok(data)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Each key is used for one thing only, so counting begins anew each time.
fn code(key: &[u8; 32], data: &mut [u8]) -> io::Result<()> {
    let coded = Counter::new(key).and_then(|mut c| c.apply(data));
    coded.map_err(|e| io::Error::other(e.message()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_and_is_gone_afterwards() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 / 3) as u8).collect();
        let s = Spilled::put(&data).unwrap();
        assert_eq!(s.get().unwrap(), data);
        assert_eq!(s.get().unwrap(), data);
        // What is in the file is something else.
        let mut raw = vec![0u8; 1000];
        s.file.seek_read(&mut raw, 0).unwrap();
        assert_ne!(raw, data[..1000]);
        let mine = format!("crowshell-{}-", std::process::id());
        let there = || {
            let all = std::fs::read_dir(std::env::temp_dir()).unwrap();
            all.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(&mine))
        };
        assert!(there());
        drop(s);
        assert!(!there());
        assert!(Spilled::put(&[]).unwrap().get().unwrap().is_empty());
    }
}
