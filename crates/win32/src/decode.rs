//! Sound files as numbers: whatever Windows can play (MP3, AAC, FLAC, WMA, WAV, ...), read
//! piece by piece, two channels of 32-bit floats. Media Foundation, from files only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/source-reader>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/processing-media-data-with-the-source-reader>

use std::path::Path;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MFAudioFormat_Float,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFStartup,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToInt64,
};
use windows::core::{GUID, PCWSTR};

/// Media Foundation counts in tenths of microseconds.
const SECOND: f64 = 10_000_000.0;

/// Starts Media Foundation, once for the process; it ends with it.
pub(crate) fn start() -> crate::Result<()> {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut r = Ok(());
    STARTED.call_once(|| {
        // SAFETY: documented arguments; the matching MFShutdown would only be at exit, where
        // Windows cleans up by itself.
        r = unsafe { MFStartup(MF_VERSION, 0) };
    });
    r
}

/// An open sound file. Stays on the thread it was opened on, which needs a COM apartment.
pub struct Decoder {
    reader: IMFSourceReader,
    /// Samples of a channel each second.
    pub rate: u32,
    channels: usize,
    /// How long it is.
    pub seconds: f64,
}

/// A piece of sound: when it is, and its samples (left, right, left, right...).
pub struct Piece {
    pub at: f64,
    pub samples: Vec<f32>,
}

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

impl Decoder {
    pub fn open(path: &Path) -> crate::Result<Self> {
        start()?;
        let w = crate::wide(&path.to_string_lossy());
        // SAFETY: a NUL-terminated path; COM interfaces are released on drop; the property
        // is cleared once.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(PCWSTR(w.as_ptr()), None)?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader.SetStreamSelection(AUDIO, true)?;
            let want: IMFMediaType = MFCreateMediaType()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            reader.SetCurrentMediaType(AUDIO, None, &want)?;
            let got = reader.GetCurrentMediaType(AUDIO)?;
            let rate = got.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = got.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
            let seconds = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|mut v| {
                    let n = PropVariantToInt64(&v).ok();
                    let _ = PropVariantClear(&mut v);
                    n
                })
                .map_or(0.0, |n| n as f64 / SECOND);
            if rate == 0 || channels == 0 {
                return Err(E_FAIL.into());
            }
            Ok(Self {
                reader,
                rate,
                channels,
                seconds,
            })
        }
    }

    /// The next piece; `None` at the end.
    pub fn read(&mut self) -> crate::Result<Option<Piece>> {
        loop {
            let (mut flags, mut at) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            // SAFETY: out-pointers are locals; the buffer is read while it is locked, within
            // the length Lock reports, and unlocked once.
            unsafe {
                self.reader.ReadSample(
                    AUDIO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut at),
                    Some(&mut sample),
                )?;
                // After an error it is not to be asked again, says the documentation.
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err(E_FAIL.into());
                }
                // Some AAC files are found out to be of another rate only while they play.
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    let now = self.reader.GetCurrentMediaType(AUDIO)?;
                    self.rate = now.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1);
                    self.channels = now.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                // A gap in the stream: there is more after it.
                let Some(sample) = sample else { continue };
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut length) = (core::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut length))?;
                let bytes = core::slice::from_raw_parts(data, length as usize);
                let samples = stereo(bytes, self.channels);
                buffer.Unlock()?;
                return Ok(Some(Piece {
                    at: at as f64 / SECOND,
                    samples,
                }));
            }
        }
    }

    /// Goes on from another time.
    pub fn seek(&mut self, seconds: f64) -> crate::Result<()> {
        let at = PROPVARIANT::from((seconds.clamp(0.0, self.seconds.max(0.0)) * SECOND) as i64);
        // SAFETY: no time format means the usual one; the value outlives the call.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &at) }
    }
}

/// Any number of channels as two: the ones in the middle and behind are heard on both
/// sides, quieter.
fn stereo(bytes: &[u8], channels: usize) -> Vec<f32> {
    let all: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        // A broken file's: one that is no number would go round in the equalizer for ever.
        .map(|v| if v.is_finite() { v } else { 0.0 })
        .collect();
    let mut out = Vec::with_capacity(all.len() / channels.max(1) * 2);
    for f in all.chunks_exact(channels.max(1)) {
        let (mut l, mut r) = match f {
            [one] => (*one, *one),
            [l, r, ..] => (*l, *r),
            [] => continue,
        };
        // Middle, deep, back left and right, side left and right.
        if let Some(middle) = f.get(2) {
            l += 0.7 * middle;
            r += 0.7 * middle;
        }
        for pair in f.get(4..).unwrap_or_default().as_chunks::<2>().0 {
            l += 0.5 * pair[0];
            r += 0.5 * pair[1];
        }
        out.extend([l, r]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a tone, as a file.
    fn tone(rate: u32) -> std::path::PathBuf {
        let mut b = Vec::new();
        let data = rate * 2;
        b.extend(b"RIFF");
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend([1, 0, 1, 0]);
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2).to_le_bytes());
        b.extend([2, 0, 16, 0]);
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        for i in 0..rate {
            let s = (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
            b.extend(((s * 16000.0) as i16).to_le_bytes());
        }
        let f = std::env::temp_dir().join(format!("crow-tone-{}-{rate}.wav", std::process::id()));
        std::fs::write(&f, b).unwrap();
        f
    }

    #[test]
    fn reads_a_file_whole_and_from_the_middle() {
        let _com = crate::com::init_mta();
        let f = tone(22_050);
        let mut d = Decoder::open(&f).unwrap();
        assert_eq!(d.rate, 22_050);
        assert!((d.seconds - 1.0).abs() < 0.01, "{}", d.seconds);
        let count = |d: &mut Decoder| {
            let (mut n, mut top) = (0, 0.0f32);
            while let Some(p) = d.read().unwrap() {
                n += p.samples.len() / 2;
                top = p.samples.iter().fold(top, |m, s| m.max(s.abs()));
            }
            (n, top)
        };
        let (n, top) = count(&mut d);
        assert_eq!(n, 22_050);
        assert!((top - 16000.0 / 32768.0).abs() < 0.01);
        d.seek(0.5).unwrap();
        let (n, _) = count(&mut d);
        assert!((10_000..12_500).contains(&n), "{n}");
        drop(d);
        let _ = std::fs::remove_file(&f);
        assert!(Decoder::open(Path::new(r"C:\none.mp3")).is_err());
        // Names that would mean something in an address.
        let odd = tone(8000).with_file_name(format!("crow #1 %20 é-{}.wav", std::process::id()));
        let _ = std::fs::rename(tone(8000), &odd);
        assert!(Decoder::open(&odd).is_ok());
        let _ = std::fs::remove_file(&odd);
        // Files that are broken anywhere.
        let whole = std::fs::read(tone(8000)).unwrap();
        for at in (0..60).chain([100, 4000]) {
            let mut b = whole.clone();
            b[at] ^= 0xFF;
            for b in [&b[..], &b[..at]] {
                std::fs::write(&odd, b).unwrap();
                if let Ok(mut d) = Decoder::open(&odd) {
                    let _ = d.seek(0.5);
                    for _ in 0..100 {
                        if !matches!(d.read(), Ok(Some(_))) {
                            break;
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&odd);
        let _ = std::fs::remove_file(tone(8000));
    }

    #[test]
    fn many_channels_become_two() {
        let five: Vec<u8> = [0.5f32, 0.25, 0.1, 1.0, 0.2, 0.4]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let s = stereo(&five, 6);
        assert!(
            (s[0] - 0.67).abs() < 1e-5 && (s[1] - 0.52).abs() < 1e-5,
            "{s:?}"
        );
        assert_eq!(stereo(&0.5f32.to_le_bytes(), 1), [0.5, 0.5]);
        assert_eq!(stereo(&f32::NAN.to_le_bytes(), 1), [0.0, 0.0]);
    }
}
