//! Subtitles: those of the film (read as it plays), or of a file beside it (read whole), and
//! the pictures they are drawn as. Words are drawn by DirectWrite, white with a dark edge, a
//! twentieth of the picture high times the chosen size, centered at its bottom; pictures
//! (Blu-ray's, DVD's) are scaled to where the film is. Each is shown from its time to its end
//! by the screen's thread, so it comes and goes with the picture it belongs to.
//!
//! What ASS draws itself (places, colors, karaoke, fonts of its own) is not: only its words.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crow_render::ffmpeg::{self, Decoder, Input, Media, SubPart, Subtitle};
use crow_render::video::Layer;
use crow_render::{Align, Color, Pixels, Rect, Renderer, TextStyle, WEIGHT_SEMIBOLD};

use crate::screen::Timed;

/// Subtitles longer than this without an end end here.
const LONGEST: f64 = 8.0;

/// The subtitles of a film, by time.
#[derive(Default)]
pub struct Subs {
    pub list: Vec<Subtitle>,
    /// What pictures of subtitles are placed in (the film's size).
    pub canvas: (u32, u32),
    /// Drawn pictures: by subtitle and size, with their layer's id.
    drawn: HashMap<(usize, u32, u32), (u64, Arc<Pixels>)>,
    styles: HashMap<u32, TextStyle>,
    next_id: u64,
}

impl Subs {
    pub fn clear(&mut self) {
        self.list.clear();
        self.drawn.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Adds subtitles as they come; one without parts ends the one before (Blu-ray's).
    pub fn add(&mut self, subs: Vec<Subtitle>) {
        for s in subs {
            if s.parts.is_empty() {
                if let Some(last) = self
                    .list
                    .iter_mut()
                    .rev()
                    .find(|l| l.start <= s.start && l.end.is_none_or(|e| e > s.start))
                {
                    last.end = Some(s.start);
                }
                continue;
            }
            let same = self
                .list
                .iter()
                .any(|l| (l.start - s.start).abs() < 1e-3 && l.parts == s.parts);
            if !same {
                self.list.push(s);
            }
        }
        self.list.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.drawn.clear();
    }

    /// When a subtitle ends.
    fn end(&self, i: usize) -> f64 {
        let s = &self.list[i];
        let next = self.list.get(i + 1).map(|n| n.start);
        match (s.end, next) {
            (Some(e), _) => e,
            (None, Some(n)) => n.min(s.start + LONGEST),
            (None, None) => s.start + LONGEST,
        }
    }

    /// The subtitles shown at a time.
    #[cfg(test)]
    pub fn at(&self, t: f64) -> Vec<usize> {
        (0..self.list.len())
            .filter(|&i| self.list[i].start <= t && t < self.end(i))
            .collect()
    }

    /// The layers of what is shown from `now` for a while: `dest` is where the film is in the
    /// window, `area` the window (pixels); `lift` keeps them above the controls.
    #[allow(clippy::too_many_arguments)]
    pub fn layers(
        &mut self,
        r: &Renderer,
        now: f64,
        delay: f64,
        size: f32,
        dest: [f32; 4],
        area: (f32, f32),
        lift: f32,
    ) -> Vec<Timed> {
        let mut out = Vec::new();
        let (from, to) = (now - delay - 1.0, now - delay + 20.0);
        let height = dest[3].min(area.1).max(120.0);
        let px = (height / 20.0 * size).clamp(12.0, 160.0).round() as u32;
        let width = (dest[2].min(area.0) * 0.9).max(100.0).round() as u32;
        let bottom = (dest[1] + dest[3]).min(area.1) - (height * 0.045).max(8.0) - lift;
        for i in 0..self.list.len() {
            let (start, end) = (self.list[i].start, self.end(i));
            if end < from || start > to {
                continue;
            }
            let timed = |layer| Timed {
                layer,
                from: start + delay,
                to: end + delay,
            };
            let parts = self.list[i].parts.clone();
            let mut words = Vec::new();
            for p in &parts {
                match p {
                    SubPart::Text(t) => words.push(t.clone()),
                    SubPart::Picture {
                        x,
                        y,
                        width: w,
                        height: h,
                        bgra,
                    } => {
                        let (cw, ch) = match self.canvas {
                            (0, _) | (_, 0) => (1920, 1080),
                            c => c,
                        };
                        let (sx, sy) = (dest[2] / cw as f32, dest[3] / ch as f32);
                        let key = (i, *x as u32, *y as u32);
                        let (id, pixels) = self.drawn.entry(key).or_insert_with(|| {
                            self.next_id += 1;
                            let p = Pixels {
                                width: *w,
                                height: *h,
                                data: bgra.clone(),
                            };
                            (self.next_id, Arc::new(p))
                        });
                        out.push(timed(Layer {
                            id: *id | 1 << 62,
                            pixels: pixels.clone(),
                            at: [
                                dest[0] + *x as f32 * sx,
                                dest[1] + *y as f32 * sy,
                                *w as f32 * sx,
                                *h as f32 * sy,
                            ],
                            opacity: 1.0,
                        }));
                    }
                }
            }
            if words.is_empty() {
                continue;
            }
            let key = (i, px, width);
            if !self.drawn.contains_key(&key) {
                let text = words.join("\n");
                let Some(p) = self.draw_words(r, &text, px, width) else {
                    continue;
                };
                self.next_id += 1;
                self.drawn.insert(key, (self.next_id, Arc::new(p)));
            }
            let (id, pixels) = self.drawn[&key].clone();
            let (w, h) = (pixels.width as f32, pixels.height as f32);
            out.push(timed(Layer {
                id: id | 1 << 62,
                pixels,
                at: [dest[0] + (dest[2] - w) / 2.0, bottom - h, w, h],
                opacity: 1.0,
            }));
        }
        // What is far behind is let go of.
        let keep: Vec<usize> = (0..self.list.len())
            .filter(|&i| self.end(i) >= from && self.list[i].start <= to)
            .collect();
        self.drawn.retain(|k, _| keep.contains(&k.0));
        out
    }

    fn style(&mut self, r: &Renderer, px: u32) -> Option<&TextStyle> {
        if let std::collections::hash_map::Entry::Vacant(e) = self.styles.entry(px) {
            let s = r
                .text_style(crow_theme::FONT, px as f32, WEIGHT_SEMIBOLD, Align::Center)
                .and_then(|s| s.untrimmed())
                .and_then(|s| s.wrapped())
                .ok()?;
            e.insert(s);
        }
        self.styles.get(&px)
    }

    /// Words, white with a dark edge, as small a picture as holds them.
    fn draw_words(&mut self, r: &Renderer, text: &str, px: u32, width: u32) -> Option<Pixels> {
        let style = self.style(r, px)?;
        let units: Vec<u16> = text.encode_utf16().collect();
        let edge = (px as f32 / 14.0).max(1.5);
        let h = r.measure_height(&units, style, width as f32 - 2.0 * edge) + 2.0 * edge + 2.0;
        let h = h.ceil().max(1.0) as u32;
        let rect = Rect::new(edge, edge, width as f32 - 2.0 * edge, h as f32);
        let dark = Color::rgba(0, 0, 0, 0.9);
        r.pixels(width, h, 96, |c| {
            for (dx, dy) in [
                (-1.0, 0.0),
                (1.0, 0.0),
                (0.0, -1.0),
                (0.0, 1.0),
                (-0.7, -0.7),
                (0.7, -0.7),
                (-0.7, 0.7),
                (0.7, 0.7),
            ] {
                c.text(&units, style, rect.offset(dx * edge, dy * edge), dark);
            }
            c.text(
                &units,
                style,
                rect.offset(0.0, edge * 0.6),
                Color::rgba(0, 0, 0, 0.5),
            );
            c.text(&units, style, rect, Color::rgba(255, 255, 255, 1.0));
        })
        .ok()
        .map(crop_rows)
    }
}

/// Without the empty rows at the bottom.
fn crop_rows(mut p: Pixels) -> Pixels {
    let row = p.width as usize * 4;
    let used = p
        .data
        .chunks_exact(row)
        .rposition(|r| r.iter().skip(3).step_by(4).any(|a| *a > 0))
        .map_or(1, |i| i + 1);
    p.data.truncate(used * row);
    p.height = used as u32;
    p
}

/// The code page a subtitle file is written in, when it isn't UTF-8.
fn charset(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let b = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if b.starts_with(b"\xFF\xFE") || b.starts_with(b"\xFE\xFF") || std::str::from_utf8(b).is_ok() {
        return None;
    }
    Some(format!("CP{}", crow_win32::codepage::ansi()))
}

/// Reads a subtitle file whole (on a worker): its subtitles and the size their pictures are
/// placed in.
pub fn read_file(path: &Path) -> Result<(Vec<Subtitle>, (u32, u32)), String> {
    ffmpeg::api().map_err(|e| e.to_string())?;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let input = Input::open(&path.to_string_lossy(), stop).map_err(|e| e.text)?;
    let mut input = input;
    let stream = input
        .streams()
        .into_iter()
        .find(|s| s.media == Some(Media::Subtitle))
        .ok_or("There are no subtitles in this file.")?;
    let cs = charset(path);
    let mut dec =
        Decoder::open_subtitles(&input, stream.index, cs.as_deref()).map_err(|e| e.text)?;
    let canvas = dec.canvas();
    let tb = input.time_base(stream.index);
    let start = input.start();
    let mut out = Vec::new();
    while let Ok(Some(p)) = input.read() {
        if p.stream() != stream.index {
            continue;
        }
        if let Ok(Some(mut s)) = dec.subtitle(&p, tb) {
            // Files of subtitles count from 0: their start is not the film's.
            let _ = start;
            s.end = s.end.filter(|e| *e > s.start);
            out.push(s);
        }
    }
    Ok((out, canvas))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_subrip_file_and_draws_it() {
        if ffmpeg::api().is_err() {
            eprintln!("skipped: no FFmpeg");
            return;
        }
        let dir = std::env::temp_dir().join(format!("crow-video-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.srt");
        std::fs::write(
            &f,
            "1\r\n00:00:01,000 --> 00:00:02,500\r\nHello, <i>world</i>\r\n\r\n\
             2\r\n00:00:03,000 --> 00:00:04,000\r\nTwo\r\nlines\r\n\r\n",
        )
        .unwrap();
        let (list, _) = read_file(&f).unwrap();
        assert_eq!(list.len(), 2);
        assert!((list[0].start - 1.0).abs() < 0.01 && (list[0].end.unwrap() - 2.5).abs() < 0.01);
        assert_eq!(list[1].parts, [SubPart::Text("Two\nlines".into())]);
        // Latin-1, not UTF-8.
        let g = dir.join("b.srt");
        std::fs::write(&g, b"1\r\n00:00:01,000 --> 00:00:02,000\r\nCaf\xE9\r\n\r\n").unwrap();
        let (list, _) = read_file(&g).unwrap();
        assert_eq!(list[0].parts, [SubPart::Text("Caf\u{E9}".into())]);

        let mut subs = Subs::default();
        subs.add(read_file(&f).unwrap().0);
        assert_eq!(subs.at(1.5), [0]);
        assert!(subs.at(2.7).is_empty());
        let r = Renderer::new().unwrap();
        let layers = subs.layers(
            &r,
            0.0,
            0.0,
            1.0,
            [0.0, 0.0, 1280.0, 720.0],
            (1280.0, 720.0),
            0.0,
        );
        assert_eq!(layers.len(), 2);
        let l = &layers[0].layer;
        assert!(
            l.pixels.height > 20 && l.pixels.height < 120,
            "{}",
            l.pixels.height
        );
        assert!((layers[0].from - 1.0).abs() < 0.01);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_blank_subtitle_ends_the_one_before() {
        let mut s = Subs::default();
        let pic = SubPart::Picture {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            bgra: vec![255; 4],
        };
        s.add(vec![Subtitle {
            start: 1.0,
            end: None,
            parts: vec![pic],
        }]);
        s.add(vec![Subtitle {
            start: 3.0,
            end: None,
            parts: vec![],
        }]);
        assert_eq!(s.list.len(), 1);
        assert_eq!(s.list[0].end, Some(3.0));
    }
}
