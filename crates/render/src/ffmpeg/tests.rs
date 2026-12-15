//! Films made by FFmpeg's own encoders, opened, decoded, sought and read again. Skipped, with
//! a word, where FFmpeg's DLLs are not there.

use std::path::PathBuf;

use super::testfilm::test_level;
use super::*;

fn loaded() -> bool {
    match api() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipped: {e}");
            false
        }
    }
}

fn film(name: &str, t: &TestFilm) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crow-ffmpeg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    write_test_film(&p, t).unwrap();
    p
}

fn stop() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// The pictures decoded from where the input is, and their times.
fn decode_all(input: &mut Input, d: &mut Decoder, video: usize, most: usize) -> Vec<(i64, u8)> {
    let mut got = Vec::new();
    let mut f = Frame::new().unwrap();
    let mut ended = false;
    while got.len() < most {
        if !ended {
            match input.read().unwrap() {
                Some(p) if p.stream() == video => {
                    d.send(Some(&p)).unwrap();
                }
                Some(_) => continue,
                None => {
                    d.send(None).unwrap();
                    ended = true;
                }
            }
        }
        loop {
            match d.receive(&mut f).unwrap() {
                Got::Frame => {
                    let (y, _) = f.plane(0, 1).unwrap();
                    got.push((f.pts().unwrap(), y[0]));
                    f.clear();
                }
                Got::More => break,
                Got::End => return got,
            }
        }
    }
    got
}

#[test]
fn opens_decodes_and_seeks() {
    if !loaded() {
        return;
    }
    let p = film(
        "a.mkv",
        &TestFilm {
            frames: 50,
            subtitles: vec![
                (0.2, 0.9, "Hello".into()),
                (1.0, 1.5, "Two\nlines".into()),
            ],
            ..Default::default()
        },
    );
    let mut input = Input::open(&p.to_string_lossy(), stop()).unwrap();
    assert!(input.format().0.contains("matroska"));
    let streams = input.streams();
    assert_eq!(streams.len(), 3);
    let v = &streams[0];
    assert_eq!(v.media, Some(Media::Video));
    assert_eq!((v.width, v.height, v.codec.as_str()), (64, 48, "ffv1"));
    assert_eq!(v.fps, Some(25.0));
    assert_eq!(streams[1].media, Some(Media::Audio));
    assert_eq!((streams[1].sample_rate, streams[1].channels), (48_000, 2));
    assert_eq!(streams[2].media, Some(Media::Subtitle));
    assert!((input.duration().unwrap() - 2.0).abs() < 0.1);

    let mut d = Decoder::open(&input, 0, Accel::Software { threads: 2 }).unwrap();
    assert!(!d.on_gpu);
    let tb = input.time_base(0);
    let all = decode_all(&mut input, &mut d, 0, 100);
    assert_eq!(all.len(), 50);
    for (i, (pts, y)) in all.iter().enumerate() {
        assert_eq!(*y, test_level(i as u32));
        assert!((*pts as f64 * tb - i as f64 / 25.0).abs() < 0.002);
    }

    // To 1.2 s: from the key frame before it (every 10th), on to it.
    input.seek(1.2, Seek::Before).unwrap();
    d.flush();
    let after = decode_all(&mut input, &mut d, 0, 5);
    let first = after[0].0 as f64 * tb;
    assert!(first <= 1.2 + 0.001 && first >= 0.8 - 0.001, "{first}");
    assert_eq!(after[0].1, test_level((first * 25.0).round() as u32));
    input.seek(1.2, Seek::Nearest).unwrap();
    d.flush();
    let near = decode_all(&mut input, &mut d, 0, 1);
    assert!((near[0].0 as f64 * tb - 1.2).abs() <= 0.41);
}

#[test]
fn reads_subtitles_and_sound() {
    if !loaded() {
        return;
    }
    let p = film(
        "b.mkv",
        &TestFilm {
            subtitles: vec![(0.2, 0.6, "Hello <i>there</i>".into())],
            ..Default::default()
        },
    );
    let mut input = Input::open(&p.to_string_lossy(), stop()).unwrap();
    let mut subs = Decoder::open(&input, 2, Accel::Software { threads: 1 }).unwrap();
    let mut sound = Decoder::open(&input, 1, Accel::Software { threads: 1 }).unwrap();
    let (stb, _) = (input.time_base(2), ());
    let mut said = Vec::new();
    let mut heard = Vec::new();
    let mut f = Frame::new().unwrap();
    let mut res: Option<Resampler> = None;
    while let Some(p) = input.read().unwrap() {
        match p.stream() {
            2 => said.extend(subs.subtitle(&p, stb).unwrap()),
            1 => {
                sound.send(Some(&p)).unwrap();
                while sound.receive(&mut f).unwrap() == Got::Frame {
                    let r = res.get_or_insert_with(|| Resampler::new(&f, 44_100).unwrap());
                    assert!(r.fits(&f, 44_100));
                    r.run(&f, &mut heard).unwrap();
                    f.clear();
                }
            }
            _ => {}
        }
    }
    assert_eq!(said.len(), 1);
    let s = &said[0];
    assert!((s.start - 0.2).abs() < 0.01, "{s:?}");
    assert!((s.end.unwrap() - 0.6).abs() < 0.01, "{s:?}");
    assert_eq!(s.parts, [SubPart::Text("Hello there".into())]);
    // A second of sound at 44.1 kHz, give or take what the resampler keeps.
    let frames = heard.len() / 2;
    assert!(frames > 42_000 && frames <= 44_100, "{frames}");
    assert!(heard.iter().any(|s| s.abs() > 0.05));

    // Twice as fast, the pitch kept: half as long.
    let mut faster = AudioFilter::new("atempo=2", 44_100).unwrap();
    let mut out = Vec::new();
    for chunk in heard.chunks(2048) {
        faster.push(chunk).unwrap();
        faster.pull(&mut out).unwrap();
    }
    let n = out.len() / 2;
    assert!(n > frames / 2 - 4000 && n < frames / 2 + 1000, "{n}");
}

#[test]
fn mp4_with_mpeg4_and_flac() {
    if !loaded() {
        return;
    }
    let p = film(
        "c.mp4",
        &TestFilm {
            container: "mp4",
            video: "mpeg4",
            audio: Some("flac"),
            width: 96,
            height: 64,
            ..Default::default()
        },
    );
    let mut input = Input::open(&p.to_string_lossy(), stop()).unwrap();
    let s = input.streams();
    assert_eq!(s[0].codec, "mpeg4");
    assert_eq!(s[1].codec, "flac");
    let mut d = Decoder::open(&input, 0, Accel::Software { threads: 0 }).unwrap();
    let all = decode_all(&mut input, &mut d, 0, 100);
    // MP4 may leave the last picture out of its edit list.
    assert!((24..=25).contains(&all.len()), "{}", all.len());
    // Lossy: near the gray it was.
    assert!(all[10].1.abs_diff(test_level(10)) < 6);
    // A picture of it.
    input.seek(0.5, Seek::Before).unwrap();
    d.flush();
    let mut f = Frame::new().unwrap();
    loop {
        // Frame threads give their first picture late: at the end, what is left.
        let p = input.read().unwrap();
        if p.as_ref().is_none_or(|p| p.stream() == 0) {
            d.send(p.as_ref()).unwrap();
            if d.receive(&mut f).unwrap() == Got::Frame {
                break;
            }
        }
    }
    let px = Scaler::default().bgra(&f, 48, 32).unwrap();
    assert_eq!((px.width, px.height), (48, 32));
    assert_eq!(px.data[3], 255);
    // Deinterlacing, as for a film that needs it.
    if super::audio::has_filter("bwdif") {
        let mut v = VideoFilter::new(&f, (1, 25), "bwdif=mode=send_field:deint=all").unwrap();
        let mut out = Frame::new().unwrap();
        for _ in 0..3 {
            let mut g = f.clone_ref().unwrap();
            v.push(&mut g).unwrap();
        }
        assert!(v.pull(&mut out).unwrap());
        assert_eq!(out.width(), 96);
    }
}

#[test]
fn a_missing_file_says_so() {
    if !loaded() {
        return;
    }
    let e = Input::open(r"C:\no such folder\film.mkv", stop())
        .err()
        .unwrap();
    assert!(!e.text.is_empty());
    assert_eq!(ass_text("0,0,Default,,0,0,0,,{\\i1}Hi{\\i0}\\Nyou"), "Hi\nyou");
}

use super::codec::ass_text;
