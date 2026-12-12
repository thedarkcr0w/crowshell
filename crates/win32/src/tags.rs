//! What a song or film says about itself: title, artist, album and the like, through
//! Windows' property system, which knows the tags of all the kinds of files Windows plays.
//! <https://learn.microsoft.com/en-us/windows/win32/properties/music-bumper>

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt64,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_BESTEFFORT, GPS_READWRITE, IPropertyStore, PSCoerceToCanonicalValue,
    PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub genre: String,
    pub track: u32,
    /// Of a set of several.
    pub disc: u32,
    pub year: u32,
    pub seconds: f64,
    /// Windows' stars, as Windows Media Player writes them: 0 for none, else 1 to 99
    /// (1, 25, 50, 75, 99 for one to five).
    /// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-rating>
    pub rating: u32,
}

/// Reads the file: worker threads with COM only.
pub fn read(path: &Path) -> Option<Tags> {
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path; the store is released on drop.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_BESTEFFORT) }
            .ok()?;
    let text = |name: &str| value(&store, name, as_text).unwrap_or_default();
    let number = |name: &str| value(&store, name, as_number).unwrap_or(0);
    let first = |list: String| {
        list.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    // "1/2", of two.
    let set = text("System.Music.PartOfSet");
    Some(Tags {
        title: text("System.Title"),
        artist: text("System.Music.Artist"),
        album_artist: text("System.Music.AlbumArtist"),
        album: text("System.Music.AlbumTitle"),
        genre: first(text("System.Music.Genre")),
        track: number("System.Music.TrackNumber") as u32,
        disc: set
            .split('/')
            .next()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0),
        year: number("System.Media.Year") as u32,
        seconds: number("System.Media.Duration") as f64 / 10_000_000.0,
        rating: number("System.Rating").min(99) as u32,
    })
}

/// Writes what is different in `new` from `old` into the file. What is empty is taken out.
/// Worker threads with COM only; an error when the file is in use or of a kind Windows can't
/// write to.
/// <https://learn.microsoft.com/en-us/windows/win32/properties/building-property-handlers-property-stores>
pub fn write(path: &Path, old: &Tags, new: &Tags) -> crate::Result<()> {
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path; the store is released on drop.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_READWRITE) }?;
    let set = |name: &str, mut v: PROPVARIANT| {
        let name = crate::wide(name);
        let mut key = PROPERTYKEY::default();
        // SAFETY: a NUL-terminated name; the key and the value outlive their calls.
        unsafe {
            PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key)?;
            if !v.is_empty() {
                PSCoerceToCanonicalValue(&key, &mut v)?;
            }
            store.SetValue(&key, &v)
        }
    };
    let text = |s: &str| match s.trim() {
        "" => PROPVARIANT::default(),
        s => PROPVARIANT::from(s),
    };
    let number = |n: u32| match n {
        0 => PROPVARIANT::default(),
        n => PROPVARIANT::from(n),
    };
    for (name, was, is) in [
        ("System.Title", &old.title, &new.title),
        ("System.Music.Artist", &old.artist, &new.artist),
        (
            "System.Music.AlbumArtist",
            &old.album_artist,
            &new.album_artist,
        ),
        ("System.Music.AlbumTitle", &old.album, &new.album),
        ("System.Music.Genre", &old.genre, &new.genre),
    ] {
        if was != is {
            set(name, text(is))?;
        }
    }
    for (name, was, is) in [
        ("System.Music.TrackNumber", old.track, new.track),
        ("System.Media.Year", old.year, new.year),
        ("System.Rating", old.rating, new.rating.min(99)),
    ] {
        if was != is {
            set(name, number(is))?;
        }
    }
    // SAFETY: a live store.
    unsafe { store.Commit() }
}

/// The words of a song, where its file has them (an MP3's `USLT`, as Windows Media Player
/// wrote them, and the like). Worker threads with COM only.
/// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-music-lyrics>
pub fn lyrics(path: &Path) -> Option<String> {
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path; the store is released on drop.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_BESTEFFORT) }
            .ok()?;
    value(&store, "System.Music.Lyrics", as_text)
}

/// Gives a file Windows' stars, `rating` 1 to 99 ([`Tags::rating`]), or takes them away (0).
/// As [`write`].
pub fn rate(path: &Path, rating: u32) -> crate::Result<()> {
    let old = Tags {
        rating: u32::MAX,
        ..Tags::default()
    };
    write(
        path,
        &old,
        &Tags {
            rating,
            ..old.clone()
        },
    )
}

fn value<T>(
    store: &IPropertyStore,
    name: &str,
    f: impl FnOnce(&PROPVARIANT) -> Option<T>,
) -> Option<T> {
    let name = crate::wide(name);
    let mut key = PROPERTYKEY::default();
    // SAFETY: a NUL-terminated name; the out-pointer outlives its call; the value is
    // cleared once, after it was read.
    unsafe {
        PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key).ok()?;
        let mut v = store.GetValue(&key).ok()?;
        let out = f(&v);
        let _ = PropVariantClear(&mut v);
        out
    }
}

fn as_text(v: &PROPVARIANT) -> Option<String> {
    // SAFETY: a live value; the text (CoTaskMemAlloc'd) is read once and freed once.
    unsafe {
        let p = PropVariantToStringAlloc(v).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

fn as_number(v: &PROPVARIANT) -> Option<u64> {
    // SAFETY: a live value.
    unsafe { PropVariantToUInt64(v) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_a_sound_is() {
        let _com = crate::com::init_sta();
        let f = Path::new(r"C:\Windows\Media\tada.wav");
        if f.is_file() {
            let t = read(f).unwrap();
            assert!((0.2..10.0).contains(&t.seconds), "{t:?}");
        }
        assert!(read(Path::new(r"C:\none.mp3")).is_none());
    }

    /// An MP3 with a title and an artist, before 2 s of silence.
    fn mp3() -> Vec<u8> {
        let mut frames = Vec::new();
        for (id, text) in [(b"TIT2", "Sålt 😀"), (b"TPE1", "Ida; Ole")] {
            let mut t = vec![1, 0xFF, 0xFE];
            t.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            frames.extend(id);
            frames.extend((t.len() as u32).to_be_bytes());
            frames.extend([0, 0]);
            frames.extend(t);
        }
        let mut b = b"ID3\x03\0\0\0\0\0".to_vec();
        b.push(frames.len() as u8);
        b.extend(frames);
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        b.extend(frame.repeat(80));
        b
    }

    /// The same with words: UTF-16, as Windows Media Player wrote them.
    fn mp3_with_lyrics(words: &str) -> Vec<u8> {
        let mut body = vec![1u8];
        body.extend(b"eng");
        body.extend([0xFF, 0xFE, 0, 0, 0xFF, 0xFE]);
        body.extend(words.encode_utf16().flat_map(u16::to_le_bytes));
        let mut frames = b"USLT".to_vec();
        frames.extend((body.len() as u32).to_be_bytes());
        frames.extend([0, 0]);
        frames.extend(body);
        let mut b = b"ID3\x03\0\0\0\0\0".to_vec();
        b.push(frames.len() as u8);
        b.extend(frames);
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        b.extend(frame.repeat(80));
        b
    }

    #[test]
    fn reads_the_words_of_a_song() {
        let _com = crate::com::init_sta();
        let f = std::env::temp_dir().join(format!("crow-words-{}.mp3", std::process::id()));
        std::fs::write(&f, mp3_with_lyrics("Line one\r\nLine twø")).unwrap();
        assert_eq!(lyrics(&f).as_deref(), Some("Line one\r\nLine twø"));
        std::fs::write(&f, mp3()).unwrap();
        assert_eq!(lyrics(&f), None);
        let _ = std::fs::remove_file(&f);
        assert_eq!(lyrics(Path::new(r"C:\none.mp3")), None);
    }

    fn comments() -> Vec<u8> {
        let mut b = Vec::new();
        for t in ["crow", "TITLE=Salt", "ARTIST=Ida", "TRACKNUMBER=3/9"] {
            b.extend((t.len() as u32).to_le_bytes());
            b.extend(t.as_bytes());
            if t == "crow" {
                b.extend(3u32.to_le_bytes());
            }
        }
        b
    }

    /// The start of a FLAC file, without sound.
    fn flac() -> Vec<u8> {
        let mut b = b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0".to_vec();
        b.extend([0x0A, 0xC4, 0x42, 0xF0, 0, 1, 0x58, 0x88]);
        b.extend([0; 16]);
        let c = comments();
        b.extend([0x84, 0, 0, c.len() as u8]);
        b.extend(c);
        b
    }

    /// An Ogg file's first pages, with one Opus stream.
    fn ogg() -> Vec<u8> {
        let mut head = b"OpusHead\x01\x02\0\0\x80\xBB\0\0\0\0\0".to_vec();
        let mut tags = b"OpusTags".to_vec();
        tags.extend(comments());
        let mut b = Vec::new();
        for (n, body) in [&mut head, &mut tags].into_iter().enumerate() {
            b.extend(b"OggS\0");
            b.push(if n == 0 { 2 } else { 0 });
            b.extend([0; 8]);
            b.extend(7u32.to_le_bytes());
            b.extend((n as u32).to_le_bytes());
            b.extend([0; 4]);
            b.push(1);
            b.push(body.len() as u8);
            b.append(body);
        }
        b
    }

    /// Boxes of an MP4 in each other, without sound.
    fn mp4() -> Vec<u8> {
        let part = |id: &[u8; 4], body: &[u8]| {
            let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
            b.extend(id);
            b.extend(body);
            b
        };
        let data = part(b"data", b"\0\0\0\x01\0\0\0\0Salt");
        let list = part(b"ilst", &part(b"\xA9nam", &data));
        let handler = part(b"hdlr", b"\0\0\0\0\0\0\0\0mdirappl\0\0\0\0\0\0\0\0\0\0");
        let meta = part(b"meta", &[b"\0\0\0\0", &handler[..], &list].concat());
        let mut head = vec![0u8; 100];
        (head[14], head[19]) = (3, 200);
        let moov = [part(b"mvhd", &head), part(b"udta", &meta)].concat();
        [
            part(b"ftyp", b"M4A \0\0\0\0M4A mp42isom"),
            part(b"moov", &moov),
        ]
        .concat()
    }

    /// Whole files and broken ones: lengths that can't be, ends in the middle.
    #[test]
    fn broken_files_do_no_harm() {
        let _com = crate::com::init_sta();
        let mut x = 0x2545_F491u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let name =
            |e: &str| std::env::temp_dir().join(format!("crow-odd-{}.{e}", std::process::id()));
        for (ending, whole) in [
            ("mp3", mp3()),
            ("flac", flac()),
            ("opus", ogg()),
            ("ogg", ogg()),
            ("m4a", mp4()),
        ] {
            let f = name(ending);
            std::fs::write(&f, &whole).unwrap();
            let t = read(&f);
            if ending == "mp3" {
                let t = t.unwrap();
                assert_eq!((t.title.as_str(), t.seconds.round()), ("Sålt 😀", 2.0));
            }
            for _ in 0..40 {
                let mut b = whole.clone();
                // Mostly in what is told, not in what is heard.
                let told = b.len().min(220);
                for _ in 0..1 + next(4) {
                    let at = next(told);
                    match next(4) {
                        0 => b[at] = next(256) as u8,
                        1 => b[at..(at + 4).min(told)].fill(0xFF),
                        2 => b[at..(at + 4).min(told)].fill(0),
                        _ => b[at] ^= 1 << next(8),
                    }
                }
                if next(4) == 0 {
                    b.truncate(next(told));
                }
                // (A virus scanner may be looking at the last one.)
                let written = (0..50).any(|_| {
                    let w = std::fs::write(&f, &b);
                    if w.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    w.is_ok()
                });
                assert!(written);
                let _ = read(&f);
                if let Ok(mut d) = crate::decode::Decoder::open(&f) {
                    let _ = d.seek(1.0);
                    let _ = (d.read(), d.read());
                }
            }
            let _ = std::fs::remove_file(&f);
        }
    }

    #[test]
    fn writes_what_changed() {
        let _com = crate::com::init_sta();
        let f = std::env::temp_dir().join(format!("crow-tags-{}.mp3", std::process::id()));
        // Silence: MPEG 1 layer 3, 128 kbit/s, 44.1 kHz.
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        std::fs::write(&f, frame.repeat(80)).unwrap();
        let old = read(&f).unwrap();
        let mut new = Tags {
            title: "Salt".into(),
            artist: "Ida Nørgaard".into(),
            album: "Slow Light".into(),
            genre: "Folk".into(),
            track: 4,
            year: 2023,
            ..old.clone()
        };
        write(&f, &old, &new).unwrap();
        let t = read(&f).unwrap();
        assert_eq!((&t.title, &t.artist), (&new.title, &new.artist));
        assert_eq!((&t.album, &t.genre), (&new.album, &new.genre));
        assert_eq!((t.track, t.year), (4, 2023));
        // Four stars, as Windows Media Player gives them.
        new.rating = 75;
        write(&f, &t, &new).unwrap();
        let t = read(&f).unwrap();
        assert_eq!(t.rating, 75);
        new.genre.clear();
        new.track = 0;
        new.rating = 0;
        write(&f, &t, &new).unwrap();
        let t = read(&f).unwrap();
        assert_eq!((t.genre.as_str(), t.track, t.rating), ("", 0, 0));
        rate(&f, 50).unwrap();
        let t = read(&f).unwrap();
        assert_eq!((t.rating, t.title.as_str()), (50, "Salt"));
        assert_eq!(t.title, "Salt");
        let _ = std::fs::remove_file(&f);
    }
}
