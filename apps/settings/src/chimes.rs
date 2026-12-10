//! CrowShell's own sounds for events: three small families of chimes, made from sines when
//! one of them is chosen and kept as WAV files in `%LOCALAPPDATA%\CrowShell\sounds`. Nothing
//! is recorded and nothing is shipped.

use std::path::{Path, PathBuf};

use crow_win32::soundscheme::{SIGN_IN, Sounds};

const RATE: f32 = 44_100.0;

/// What it sounds like.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Voice {
    /// Soft bells with a long tail, as Windows 7's.
    Glass,
    /// Warm keys, as Windows XP's.
    Keys,
    /// Short wooden bars.
    Wood,
}

pub const FAMILIES: [(&str, Voice); 3] = [
    ("Glass", Voice::Glass),
    ("Retro", Voice::Keys),
    ("Wood", Voice::Wood),
];

/// When (seconds), which note (half tones above the family's own), how loud, how long.
type Note = (f32, i32, f32, f32);

/// The events, and what is played for each.
#[rustfmt::skip]
const PHRASES: [(&str, &str, &[Note]); 17] = [
    (SIGN_IN, "Sign in", &[
        (0.00, -12, 0.5, 3.4), (0.00, 0, 0.5, 2.6), (0.16, 4, 0.5, 2.4), (0.32, 7, 0.55, 2.4),
        (0.52, 11, 0.5, 2.6), (0.74, 14, 0.6, 2.8), (0.74, -5, 0.35, 2.8), (1.18, 19, 0.35, 2.4),
    ]),
    ("WindowsLogoff", "Sign out", &[
        (0.00, 14, 0.5, 1.6), (0.18, 11, 0.5, 1.6), (0.36, 7, 0.5, 1.8), (0.58, 0, 0.6, 2.0),
        (0.58, -12, 0.4, 2.2),
    ]),
    (".Default", "Beep", &[(0.0, 7, 0.5, 0.7)]),
    ("SystemAsterisk", "Information", &[(0.0, 7, 0.5, 0.9), (0.11, 12, 0.5, 1.1)]),
    ("SystemNotification", "System", &[(0.0, 7, 0.45, 0.8), (0.11, 11, 0.45, 1.0)]),
    ("SystemExclamation", "Warning", &[(0.0, 4, 0.55, 0.8), (0.15, 4, 0.55, 1.0), (0.15, -3, 0.4, 1.0)]),
    ("SystemHand", "Error", &[(0.0, -4, 0.6, 1.0), (0.16, -5, 0.6, 1.4), (0.16, -12, 0.5, 1.4)]),
    ("Notification.Default", "Notification", &[(0.0, 12, 0.45, 0.9), (0.10, 16, 0.5, 1.2)]),
    ("Notification.IM", "Message", &[(0.0, 14, 0.45, 0.7), (0.08, 19, 0.45, 0.9)]),
    ("Notification.SMS", "Text", &[(0.0, 14, 0.45, 0.7), (0.08, 14, 0.35, 0.7), (0.16, 19, 0.45, 0.9)]),
    ("Notification.Mail", "Mail", &[(0.0, 7, 0.45, 0.9), (0.10, 12, 0.45, 0.9), (0.20, 14, 0.5, 1.2)]),
    ("Notification.Reminder", "Reminder", &[
        (0.0, 12, 0.5, 0.9), (0.18, 7, 0.45, 0.9), (0.36, 12, 0.5, 1.2),
    ]),
    ("DeviceConnect", "Plugged in", &[(0.0, 0, 0.5, 0.7), (0.12, 7, 0.5, 0.9)]),
    ("DeviceDisconnect", "Unplugged", &[(0.0, 7, 0.5, 0.7), (0.12, 0, 0.5, 0.9)]),
    ("DeviceFail", "Device failed", &[(0.0, 0, 0.5, 0.5), (0.12, 0, 0.5, 0.5), (0.24, -5, 0.5, 0.9)]),
    ("LowBatteryAlarm", "Battery low", &[(0.0, 9, 0.5, 0.9), (0.22, 4, 0.5, 1.1)]),
    ("CriticalBatteryAlarm", "Battery empty", &[
        (0.0, 9, 0.55, 0.6), (0.18, 4, 0.55, 0.6), (0.36, 0, 0.6, 1.2),
    ]),
];

/// Loudness over time of one partial: up in `attack` seconds, then dying away.
fn envelope(t: f32, attack: f32, half: f32) -> f32 {
    (t / attack).min(1.0) * 0.5f32.powf(t / half)
}

impl Voice {
    /// The frequency of note 0.
    fn base(self) -> f32 {
        match self {
            Voice::Glass => 349.23, // F
            Voice::Keys => 311.13,  // E flat
            Voice::Wood => 392.0,   // G
        }
    }

    /// One note, `t` seconds after it was struck.
    fn sample(self, f: f32, t: f32, long: f32) -> f32 {
        let sine = |times: f32| (std::f32::consts::TAU * f * times * t).sin();
        match self {
            Voice::Glass => {
                0.62 * sine(1.0) * envelope(t, 0.012, long * 0.20)
                    + 0.20 * sine(2.003) * envelope(t, 0.006, long * 0.13)
                    + 0.10 * sine(3.01) * envelope(t, 0.004, long * 0.07)
                    + 0.08 * sine(5.43) * envelope(t, 0.002, long * 0.03)
            }
            Voice::Keys => {
                // A sine bent by another one, as in an electric piano.
                let bend = 1.6 * sine(1.0) * envelope(t, 0.002, long * 0.10)
                    + 0.25 * sine(14.0) * envelope(t, 0.001, 0.03);
                let body = (std::f32::consts::TAU * f * t + bend).sin();
                0.72 * body * envelope(t, 0.006, long * 0.18)
                    + 0.28 * sine(0.5) * envelope(t, 0.02, long * 0.22)
            }
            Voice::Wood => {
                0.80 * sine(1.0) * envelope(t, 0.003, long * 0.055)
                    + 0.25 * sine(3.93) * envelope(t, 0.001, long * 0.020)
                    + 0.10 * sine(9.2) * envelope(t, 0.001, 0.008)
            }
        }
    }
}

/// A phrase, as loudness from -1 to 1.
fn play(voice: Voice, notes: &[Note]) -> Vec<f32> {
    let end = notes.iter().map(|n| n.0 + n.3).fold(0.0, f32::max) + 0.3;
    let mut out = vec![0.0f32; (end * RATE) as usize];
    for &(at, note, loud, long) in notes {
        let f = voice.base() * 2f32.powf(note as f32 / 12.0);
        let from = (at * RATE) as usize;
        for (i, s) in out[from..].iter_mut().enumerate() {
            *s += loud * voice.sample(f, i as f32 / RATE, long);
        }
    }
    // A little room around it: what was heard comes back, quieter and duller.
    let room = match voice {
        Voice::Glass => 0.34,
        Voice::Keys => 0.22,
        Voice::Wood => 0.14,
    };
    for (ms, part) in [(43.0, 1.0), (71.0, 0.8), (109.0, 0.6)] {
        let d = (ms / 1000.0 * RATE) as usize;
        let mut dull = 0.0;
        for i in d..out.len() {
            dull += 0.35 * (out[i - d] - dull);
            out[i] += room * part * 0.5 * dull;
        }
    }
    // As loud as Windows' own, and never cut off at the end.
    let top = out.iter().fold(0.001f32, |m, s| m.max(s.abs()));
    let fade = (0.12 * RATE) as usize;
    let n = out.len();
    for (i, s) in out.iter_mut().enumerate() {
        *s *= 0.42 / top * ((n - 1 - i) as f32 / fade as f32).min(1.0);
    }
    out
}

/// A WAV file: 16 bits, one channel.
fn wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend(b"RIFF");
    b.extend((36 + data).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); // PCM
    b.extend(1u16.to_le_bytes());
    b.extend((RATE as u32).to_le_bytes());
    b.extend((RATE as u32 * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(data.to_le_bytes());
    for s in samples {
        b.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

fn folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("sounds"))
}

fn write(dir: &Path, voice: Voice) -> std::io::Result<Sounds> {
    std::fs::create_dir_all(dir)?;
    PHRASES
        .iter()
        .map(|(event, name, notes)| {
            let f = dir.join(format!("{name}.wav"));
            if !f.is_file() {
                std::fs::write(&f, wav(&play(voice, notes)))?;
            }
            Ok((event.to_string(), f.to_string_lossy().into_owned()))
        })
        .collect()
}

/// Makes the sounds of a family, where they are not there yet, and says which are for which
/// events. Takes a moment the first time.
pub fn make(name: &str) -> std::io::Result<Sounds> {
    let family = FAMILIES.iter().find(|f| f.0 == name);
    match (family, folder()) {
        (Some((name, voice)), Some(dir)) => write(&dir.join(name), *voice),
        _ => Err(std::io::Error::other("there is no such scheme")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_whole() {
        for (_, voice) in FAMILIES {
            for (event, _, notes) in PHRASES {
                let s = play(voice, notes);
                let top = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!((0.2..0.5).contains(&top), "{voice:?} {event}: {top}");
                // They begin and end silently, so nothing clicks.
                assert!(s[0].abs() < 0.01 && s[s.len() - 1].abs() < 0.001);
            }
        }
        let w = wav(&[0.0, 1.0]);
        assert_eq!(w.len(), 48);
        assert_eq!(w[46..], 32767i16.to_le_bytes());
    }

    #[test]
    fn writes_a_family() {
        let dir = std::env::temp_dir().join(format!("crow-chimes-{}", std::process::id()));
        let made = write(&dir, Voice::Wood).unwrap();
        assert_eq!(made.len(), PHRASES.len());
        assert!(made.iter().all(|(_, f)| Path::new(f).is_file()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(make("None of them").is_err());
    }
}
