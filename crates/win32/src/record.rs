//! Recording the microphone into a WAV file, and playing sound files.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/capturing-a-stream>
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/audclnt-streamflags-xxx-constants>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/playsoundapi/nf-playsoundapi-playsoundw>

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, PlaySoundW, SND_ASYNC, SND_FILENAME, SND_LOOP,
    SND_NODEFAULT, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::PCWSTR;

/// Samples a second; one channel of 16 bits.
pub const RATE: u32 = 48_000;
const HEADER: usize = 44;

/// What a WAV file with so many bytes of sound begins with.
fn header(bytes: u32) -> [u8; HEADER] {
    let mut h = [0; HEADER];
    let mut put = |at: usize, v: &[u8]| h[at..at + v.len()].copy_from_slice(v);
    put(0, b"RIFF");
    put(4, &(bytes + 36).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes()); // PCM
    put(22, &1u16.to_le_bytes()); // channels
    put(24, &RATE.to_le_bytes());
    put(28, &(RATE * 2).to_le_bytes());
    put(32, &2u16.to_le_bytes());
    put(34, &16u16.to_le_bytes());
    put(36, b"data");
    put(40, &bytes.to_le_bytes());
    h
}

/// Seconds of sound in a WAV file, going by its header.
pub fn seconds(path: &Path) -> Option<f32> {
    use std::io::Read;
    let mut h = [0; HEADER];
    let mut f = File::open(path).ok()?;
    f.read_exact(&mut h).ok()?;
    let word = |at: usize| u32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
    if &h[..4] != b"RIFF" || &h[8..12] != b"WAVE" || word(28) == 0 {
        return None;
    }
    let size = f.metadata().ok()?.len().saturating_sub(HEADER as u64);
    Some(size as f32 / word(28) as f32)
}

/// A recording that is going on.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    /// The loudest since it was last asked, as the bits of an `f32`.
    peak: Arc<AtomicU32>,
    samples: Arc<AtomicU64>,
    thread: Option<JoinHandle<crate::Result<()>>>,
}

impl Recorder {
    /// Records a microphone, told by its id ([`crate::sound::devices`]), into a new file; the
    /// default one when there is none of that id.
    pub fn start(path: &Path, microphone: &str) -> std::io::Result<Self> {
        let file = File::create_new(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU32::new(0));
        let samples = Arc::new(AtomicU64::new(0));
        let (s, p, k, n) = (stop.clone(), pause.clone(), peak.clone(), samples.clone());
        let microphone = microphone.to_string();
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let _com = crate::com::init_mta()?;
                record(file, &microphone, &s, &p, &k, &n)
            })?;
        Ok(Self {
            stop,
            pause,
            peak,
            samples,
            thread: Some(thread),
        })
    }

    pub fn pause(&self, on: bool) {
        self.pause.store(on, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }

    /// It ended by itself: something went wrong.
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// The loudest since this was last asked, 0 to 1.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    pub fn seconds(&self) -> f32 {
        self.samples.load(Ordering::Relaxed) as f32 / RATE as f32
    }

    /// Ends it; the file is complete then.
    pub fn stop(mut self) -> crate::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(r)) => r,
            _ => Ok(()),
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn record(
    file: File,
    microphone: &str,
    stop: &AtomicBool,
    pause: &AtomicBool,
    peak: &AtomicU32,
    samples: &AtomicU64,
) -> crate::Result<()> {
    let mut out = BufWriter::with_capacity(64 * 1024, file);
    out.write_all(&header(0))?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut bytes: u32 = 0;
    // How long it is stands at the start of the file; without it nothing plays it. So it is
    // written every few seconds, and whatever ends the recording.
    let finish = |out: &mut BufWriter<File>, bytes: u32| -> std::io::Result<()> {
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&header(bytes))?;
        out.seek(SeekFrom::End(0))?;
        out.flush()
    };
    let r = hear(
        &mut out, microphone, &format, &mut bytes, stop, pause, peak, samples, &finish,
    );
    let done = complete(out);
    r?;
    Ok(done?)
}

/// Writes what is still to be written, as far as there is room on the disk, and at the start
/// of the file how much it is.
fn complete(out: BufWriter<File>) -> std::io::Result<()> {
    let (mut f, rest) = out.into_parts();
    let put = rest.map_or(Ok(()), |rest| f.write_all(&rest));
    let bytes = f.metadata()?.len().saturating_sub(HEADER as u64) & !1;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&header(bytes.min(u64::from(u32::MAX - 36)) as u32))?;
    put
}

#[allow(clippy::too_many_arguments)]
fn hear(
    out: &mut BufWriter<File>,
    microphone: &str,
    format: &WAVEFORMATEX,
    bytes: &mut u32,
    stop: &AtomicBool,
    pause: &AtomicBool,
    peak: &AtomicU32,
    samples: &AtomicU64,
    finish: &dyn Fn(&mut BufWriter<File>, u32) -> std::io::Result<()>,
) -> crate::Result<()> {
    let mut finished = 0;
    // SAFETY: COM is initialized on this thread; `format` outlives Initialize, which copies
    // it; each buffer is read within the frames GetBuffer reports (2 bytes each, by the
    // format above) and released before the next; interfaces are released on drop.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        // One that was chosen and is not there now can't be activated.
        let chosen = (!microphone.is_empty())
            .then(|| {
                crate::sound::device(microphone)
                    .ok()?
                    .Activate(CLSCTX_ALL, None)
                    .ok()
            })
            .flatten();
        let client: IAudioClient = match chosen {
            Some(c) => c,
            None => all
                .GetDefaultAudioEndpoint(eCapture, eConsole)?
                .Activate(CLSCTX_ALL, None)?,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            5_000_000, // half a second
            0,
            format,
            None,
        )?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        // At most three hours or so: the sizes in the file are 32 bits.
        while !stop.load(Ordering::Relaxed) && *bytes < u32::MAX - 10_000_000 {
            std::thread::sleep(Duration::from_millis(25));
            if *bytes - finished > RATE * 2 * 5 {
                finished = *bytes;
                finish(out, finished)?;
            }
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (core::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * 2;
                if !pause.load(Ordering::Relaxed) && n > 0 {
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    let zeros;
                    let sound = if silent || data.is_null() {
                        zeros = vec![0u8; n];
                        zeros.as_slice()
                    } else {
                        core::slice::from_raw_parts(data, n)
                    };
                    out.write_all(sound)?;
                    *bytes += n as u32;
                    samples.fetch_add(u64::from(frames), Ordering::Relaxed);
                    let loud = sound
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| i16::from_le_bytes(*c).unsigned_abs())
                        .max()
                        .unwrap_or(0);
                    let loud = f32::from(loud) / 32768.0;
                    let was = f32::from_bits(peak.load(Ordering::Relaxed));
                    peak.store(was.max(loud).to_bits(), Ordering::Relaxed);
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

/// Plays a sound file, over and over with `again`, in place of what is playing.
pub fn play(path: &Path, again: bool) -> bool {
    let w = crate::wide(&path.to_string_lossy());
    let mut flags = SND_FILENAME | SND_ASYNC | SND_NODEFAULT;
    if again {
        flags |= SND_LOOP;
    }
    // SAFETY: NUL-terminated path; with SND_ASYNC Windows opens the file before returning.
    unsafe { PlaySoundW(PCWSTR(w.as_ptr()), None, flags) }.as_bool()
}

/// Ends what [`play`] plays.
pub fn quiet() {
    // SAFETY: no sound means: stop.
    let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_ASYNC) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_completed() {
        let p = std::env::temp_dir().join(format!("crow-wav-end-{}.wav", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let mut out = BufWriter::new(File::create_new(&p).unwrap());
        out.write_all(&header(0)).unwrap();
        out.write_all(&[1; 1001]).unwrap();
        complete(out).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b[..HEADER], header(1000));
        assert_eq!(b.len(), HEADER + 1001);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn says_how_long() {
        let p = std::env::temp_dir().join(format!("crow-wav-{}.wav", std::process::id()));
        let mut v = header(RATE * 4).to_vec();
        v.resize(HEADER + RATE as usize * 4, 0);
        std::fs::write(&p, &v).unwrap();
        assert_eq!(seconds(&p), Some(2.0));
        std::fs::write(
            &p,
            b"no sound at all, but long enough to have had a header in it",
        )
        .unwrap();
        assert_eq!(seconds(&p), None);
        let _ = std::fs::remove_file(&p);
    }
}
