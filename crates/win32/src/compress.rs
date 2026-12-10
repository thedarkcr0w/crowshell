//! Lossless compression in memory, with Windows' Compression API (XPRESS with Huffman
//! encoding: fast, and good on screenshots).
//! <https://learn.microsoft.com/en-us/windows/win32/cmpapi/using-the-compression-api>

use windows::Win32::Storage::Compression::{
    COMPRESS_ALGORITHM_XPRESS_HUFF, COMPRESSOR_HANDLE, CloseCompressor, CloseDecompressor,
    Compress, CreateCompressor, CreateDecompressor, DECOMPRESSOR_HANDLE, Decompress,
};

/// `data`, compressed; `None` when that does not make it smaller.
pub fn pack(data: &[u8]) -> Option<Vec<u8>> {
    let mut handle = COMPRESSOR_HANDLE::default();
    // SAFETY: the default allocator; the handle is closed below.
    unsafe { CreateCompressor(COMPRESS_ALGORITHM_XPRESS_HUFF, None, &mut handle) }.ok()?;
    // More room than the input takes is of no use.
    let mut out = vec![0u8; data.len()];
    let mut n = 0usize;
    // SAFETY: a live compressor; both buffers are valid for the lengths given and outlive the
    // call, which fails when the result does not fit.
    let r = unsafe {
        Compress(
            handle,
            Some(data.as_ptr().cast()),
            data.len(),
            Some(out.as_mut_ptr().cast()),
            out.len(),
            &mut n,
        )
    };
    // SAFETY: created above, closed once.
    let _ = unsafe { CloseCompressor(handle) };
    r.ok()?;
    (n < data.len()).then(|| out[..n].to_vec())
}

/// What [`pack`] made of `len` bytes, whole again.
pub fn unpack(packed: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut handle = DECOMPRESSOR_HANDLE::default();
    // SAFETY: the default allocator; the handle is closed below.
    unsafe { CreateDecompressor(COMPRESS_ALGORITHM_XPRESS_HUFF, None, &mut handle) }.ok()?;
    let mut out = vec![0u8; len];
    let mut n = 0usize;
    // SAFETY: a live decompressor; both buffers are valid for the lengths given and outlive
    // the call, which checks the packed data and fails when the result does not fit.
    let r = unsafe {
        Decompress(
            handle,
            Some(packed.as_ptr().cast()),
            packed.len(),
            Some(out.as_mut_ptr().cast()),
            out.len(),
            Some(&mut n),
        )
    };
    // SAFETY: created above, closed once.
    let _ = unsafe { CloseDecompressor(handle) };
    r.ok()?;
    (n == len).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_data_comes_back_whole() {
        let data: Vec<u8> = (0..200_000u32)
            .flat_map(|i| [(i / 700) as u8, 8, 9, 255])
            .collect();
        let packed = pack(&data).expect("smaller");
        assert!(packed.len() < data.len() / 10, "{}", packed.len());
        assert_eq!(unpack(&packed, data.len()).as_deref(), Some(&data[..]));
        assert!(unpack(&packed, data.len() - 1).is_none());
        assert!(unpack(&packed[..packed.len() / 2], data.len()).is_none());
    }

    #[test]
    fn noise_stays_as_it_is() {
        let mut x = 1u32;
        let noise: Vec<u8> = (0..50_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        assert!(pack(&noise).is_none());
        assert!(pack(&[]).is_none());
    }
}
