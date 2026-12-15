//! What is known of a film, for the information panel (Ctrl+I): the container, each track,
//! the colors and HDR, the tags, and how it is played now.

use crow_render::ffmpeg::{Media, StreamInfo, language_name};

use crate::engine::Opened;

/// A heading and its rows.
pub type Section = (String, Vec<(String, String)>);

pub fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    let (h, m, sec) = (s / 3600, s / 60 % 60, s % 60);
    match h {
        0 => format!("{m}:{sec:02}"),
        _ => format!("{h}:{m:02}:{sec:02}"),
    }
}

fn rate(bits: i64) -> String {
    match bits {
        b if b >= 1_000_000 => format!("{:.1} Mbit/s", b as f64 / 1e6),
        b if b > 0 => format!("{} kbit/s", b / 1000),
        _ => "not said".into(),
    }
}

fn fps(f: f64) -> String {
    let s = format!("{f:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string() + " frames a second"
}

fn track(s: &StreamInfo) -> Vec<(String, String)> {
    let mut rows = vec![(
        "Codec".into(),
        match &s.profile {
            Some(p) => format!("{} ({}, {p})", s.codec_long, s.codec),
            None => format!("{} ({})", s.codec_long, s.codec),
        },
    )];
    let mut add = |k: &str, v: String| {
        if !v.is_empty() {
            rows.push((k.to_string(), v));
        }
    };
    if let Some(t) = &s.title {
        add("Title", t.clone());
    }
    if let Some(l) = &s.language {
        add("Language", language_name(l));
    }
    match s.media {
        Some(Media::Video) => {
            add("Size", format!("{} \u{D7} {}", s.width, s.height));
            if let Some((n, d)) = s.sar.filter(|(n, d)| n != d) {
                add("Pixel shape", format!("{n}:{d}"));
            }
            if let Some(f) = s.fps {
                add("Frame rate", fps(f));
            }
            add(
                "Pixels",
                format!("{}, {} bits", s.pixel_format, s.bit_depth),
            );
            add("Matrix", s.matrix.clone());
            add("Primaries", s.primaries.clone());
            add("Transfer", s.transfer.clone());
            add("Range", s.range.clone());
            add(
                "Scan",
                if s.interlaced {
                    "interlaced"
                } else {
                    "progressive"
                }
                .into(),
            );
            if s.rotation != 0.0 {
                add("Turned", format!("{:.0}\u{B0}", s.rotation));
            }
        }
        Some(Media::Audio) => {
            add("Sample rate", format!("{} Hz", s.sample_rate));
            add("Channels", format!("{} ({})", s.channels, s.layout));
            add("Samples", s.sample_format.clone());
        }
        _ => {}
    }
    if s.bit_rate > 0 {
        add("Bit rate", rate(s.bit_rate));
    }
    let marks: Vec<&str> = [
        (s.default, "default"),
        (s.forced, "forced"),
        (s.hearing_impaired, "for the hard of hearing"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, n)| *n)
    .collect();
    if !marks.is_empty() {
        add("Marked", marks.join(", "));
    }
    rows
}

/// Everything, in sections. `playing`: how it is decoded and shown now.
pub fn sections(o: &Opened, playing: &[(String, String)]) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut file = vec![
        ("Name".into(), crate::playlist::name(&o.url)),
        ("Where".into(), o.url.clone()),
        (
            "Container".into(),
            format!("{} ({})", o.format.1, o.format.0),
        ),
    ];
    if let Some(d) = o.duration {
        file.push(("Length".into(), clock(d)));
    }
    if o.bit_rate > 0 {
        file.push(("Bit rate".into(), rate(o.bit_rate)));
    }
    if let Ok(m) = std::fs::metadata(&o.url) {
        file.push(("Size".into(), format!("{:.1} MB", m.len() as f64 / 1e6)));
    }
    out.push(("File".into(), file));
    if !playing.is_empty() {
        out.push(("Playing".into(), playing.to_vec()));
    }
    for s in &o.streams {
        let kind = match s.media {
            Some(Media::Video) if s.picture => "Cover",
            Some(Media::Video) => "Video",
            Some(Media::Audio) => "Sound",
            Some(Media::Subtitle) => "Subtitles",
            _ => "Data",
        };
        let chosen = [o.video, o.audio, o.subtitle].contains(&Some(s.index));
        let head = format!(
            "{kind} {}{}",
            s.index + 1,
            if chosen { " (playing)" } else { "" }
        );
        out.push((head, track(s)));
    }
    if !o.chapters.is_empty() {
        let rows = o
            .chapters
            .iter()
            .map(|(at, name)| (clock(*at), name.clone()))
            .collect();
        out.push(("Chapters".into(), rows));
    }
    if !o.tags.is_empty() {
        out.push(("Tags".into(), o.tags.clone()));
    }
    out
}

/// As text, for copying.
pub fn text(sections: &[Section]) -> String {
    let mut t = String::new();
    for (h, rows) in sections {
        t.push_str(h);
        t.push('\n');
        for (k, v) in rows {
            t.push_str(&format!("  {k}: {v}\n"));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_rates() {
        assert_eq!(clock(5.0), "0:05");
        assert_eq!(clock(754.0), "12:34");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(rate(2_500_000), "2.5 Mbit/s");
        assert_eq!(fps(23.976023), "23.976 frames a second");
        assert_eq!(fps(25.0), "25 frames a second");
    }
}
