//! The dock's glass: the desktop wallpaper behind the bar, blurred and saturated.
//!
//! The dock reserves its band as an appbar, so maximized windows stop above it and what is
//! normally behind the bar is the wallpaper. Drawing the blurred wallpaper gives the frosted
//! look without capturing the screen and without a system backdrop (which does not apply to
//! layered windows). A window dragged under the bar is not reflected in the glass.

use std::sync::{Arc, Mutex, PoisonError};

use crow_render::{Image, Pixels, Renderer, kept};
use crow_win32::PxRect;
use crow_win32::monitor::MonitorRects;
use crow_win32::wallpaper::{self, Fit};

/// Blurred wallpaper for a part of the screen, in virtual-screen pixels. Its pixels are in a
/// file ([`kept`]) and only here while they are wanted, or until they are there.
pub struct Glass {
    of: Of,
    /// What is kept: the file's name, and what it was made from.
    name: String,
    key: String,
    /// The part of the screen it is of.
    at: PxRect,
    here: Arc<Mutex<Option<Pixels>>>,
}

/// What a glass is made of.
#[derive(Clone)]
struct Of {
    /// Whose it is: each has a file of its own ("" is the dock). `None`: not worth keeping.
    whose: Option<&'static str>,
    mon: MonitorRects,
    band: PxRect,
    sigma: f32,
    saturation: f32,
}

/// CROWSHELL_SNAPSHOT_WALLPAPER=file: another wallpaper, for pictures to show around.
fn in_snapshots() -> Option<wallpaper::Wallpaper> {
    let path = std::env::var("CROWSHELL_SNAPSHOT_WALLPAPER").ok()?;
    Some(wallpaper::Wallpaper {
        path: Some(path),
        fit: Fit::Fill,
        background: (0, 0, 0),
    })
}

impl Glass {
    /// The glass for `band` on monitor `mon`, from its file or made now. `sigma` is the blur in
    /// physical pixels; 0 gives the plain wallpaper. `whose` names the file.
    pub fn build(
        r: &Renderer,
        whose: Option<&'static str>,
        mon: MonitorRects,
        band: PxRect,
        sigma: f32,
        saturation: f32,
    ) -> Option<Glass> {
        Self::make(
            r,
            Of {
                whose,
                mon,
                band,
                sigma,
                saturation,
            },
        )
    }

    fn make(r: &Renderer, of: Of) -> Option<Glass> {
        let Of {
            mon,
            band,
            sigma,
            saturation,
            ..
        } = of;
        // What was known last: the dock asks again when it has been seen.
        let wall = in_snapshots()
            .or_else(|| wallpaper::known(mon.monitor))
            .map_or_else(|| wallpaper::for_monitor(mon.monitor), Ok)
            .inspect_err(|e| eprintln!("wallpaper unavailable: {e}"))
            .ok()?;
        let m = mon.monitor;
        let margin = (3.0 * sigma).ceil() as i32;
        let region = PxRect {
            left: (band.left - margin).max(m.left),
            top: (band.top - margin).max(m.top),
            right: (band.right + margin).min(m.right),
            bottom: (band.bottom + margin).min(m.bottom),
        };
        // The margin is only there to be blurred in.
        let keep = PxRect {
            left: band.left.max(region.left),
            top: band.top.max(region.top),
            right: band.right.min(region.right),
            bottom: band.bottom.min(region.bottom),
        };
        let name = format!("glass{}-{},{}", of.whose.unwrap_or_default(), m.left, m.top);
        let file = kept::stamp(wall.path.as_deref().unwrap_or_default());
        let key = format!("{wall:?} {file} {m:?} {band:?} {sigma} {saturation}");
        let here = Arc::new(Mutex::new(None));
        if of.whose.is_some() && kept::dimensions(&name, &key) == Some(size(keep)) {
            return Some(Glass {
                of,
                name,
                key,
                at: keep,
                here,
            });
        }
        let (w, h) = (region.width().max(1) as u32, region.height().max(1) as u32);
        let (br, bg, bb) = wall.background;
        let mut strip = Pixels {
            width: w,
            height: h,
            data: [bb, bg, br, 255].repeat((w * h) as usize),
        };

        if let Some(path) = &wall.path
            && let Ok((iw, ih)) = r.file_image_size(path)
            && iw > 0
            && ih > 0
        {
            // Where the image lands on the monitor (monitor-relative pixels).
            let (mw, mh) = (m.width() as f64, m.height() as f64);
            let (iw, ih) = (iw as f64, ih as f64);
            let (dw, dh) = match wall.fit {
                Fit::Stretch => (mw, mh),
                Fit::Fit => {
                    let s = (mw / iw).min(mh / ih);
                    (iw * s, ih * s)
                }
                Fit::Center | Fit::Tile => (iw, ih),
                Fit::Fill | Fit::Span => {
                    let s = (mw / iw).max(mh / ih);
                    (iw * s, ih * s)
                }
            };
            let (dw, dh) = (dw.round() as i32, dh.round() as i32);
            let dx = (m.width() - dw) / 2;
            let dy = (m.height() - dh) / 2;
            // Intersection of the region with the image, monitor-relative.
            let rx0 = region.left - m.left;
            let ry0 = region.top - m.top;
            let x0 = rx0.max(dx);
            let y0 = ry0.max(dy);
            let x1 = (rx0 + region.width()).min(dx + dw);
            let y1 = (ry0 + region.height()).min(dy + dh);
            if x1 > x0 && y1 > y0 {
                match r.decode_file_region(
                    path,
                    (dw as u32, dh as u32),
                    (x0 - dx, y0 - dy, x1 - x0, y1 - y0),
                ) {
                    Ok(px) => paste(&mut strip, &px, (x0 - rx0) as u32, (y0 - ry0) as u32),
                    Err(e) => eprintln!("wallpaper decode failed: {e}"),
                }
            }
        }

        if sigma > 0.5 {
            blur(&mut strip, sigma);
            saturate(&mut strip, saturation);
        }
        if keep.width() <= 0 || keep.height() <= 0 {
            *here.lock().unwrap_or_else(PoisonError::into_inner) = Some(strip);
            return Some(Glass {
                of,
                name,
                key,
                at: region,
                here,
            });
        }
        let strip = cut(&strip, region, keep);
        if of.whose.is_some() {
            // Its file takes its place.
            let (name, key, copy, here) = (name.clone(), key.clone(), strip.clone(), here.clone());
            let _ = std::thread::Builder::new().spawn(move || {
                kept::keep(&name, &key, &copy);
                if kept::dimensions(&name, &key) == Some((copy.width, copy.height)) {
                    *here.lock().unwrap_or_else(PoisonError::into_inner) = None;
                }
            });
        }
        *here.lock().unwrap_or_else(PoisonError::into_inner) = Some(strip);
        Some(Glass {
            of,
            name,
            key,
            at: keep,
            here,
        })
    }

    /// The glass under `rect` (virtual-screen pixels). Areas outside the strip repeat its
    /// nearest edge.
    pub fn crop(&self, r: &Renderer, rect: PxRect) -> Option<Pixels> {
        if let Some(p) = self.crop_kept(rect) {
            return Some(p);
        }
        // Its file is gone, or another one.
        let again = Self::make(r, self.of.clone())?;
        again.crop_kept(rect)
    }

    fn crop_kept(&self, rect: PxRect) -> Option<Pixels> {
        let here = self.here.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = &*here {
            return Some(cut(p, self.at, rect));
        }
        // Only the rows that show.
        let rows = |y: i32| (y - self.at.top).clamp(0, self.at.height());
        let (first, last) = (rows(rect.top), rows(rect.bottom));
        let (first, last) = match first < last {
            true => (first, last),
            // All of it outside: the edge.
            false if first > 0 => (first - 1, first),
            false => (0, 1),
        };
        let p = kept::rows(&self.name, &self.key, first as u32..last as u32)?;
        let at = PxRect {
            top: self.at.top + first,
            bottom: self.at.top + last,
            ..self.at
        };
        Some(match at == rect {
            true => p,
            false => cut(&p, at, rect),
        })
    }

    /// The glass under `rect`, to draw at `dpi`.
    pub fn image(&self, r: &Renderer, rect: PxRect, dpi: u32) -> Option<Image> {
        Some(Image::once(self.crop(r, rect)?, dpi as f32))
    }
}

fn size(r: PxRect) -> (u32, u32) {
    (r.width().max(0) as u32, r.height().max(0) as u32)
}

/// The part `rect` of pixels that are at `at`; where there are none, their nearest edge.
fn cut(p: &Pixels, at: PxRect, rect: PxRect) -> Pixels {
    let (w, h) = size(rect);
    let mut out = vec![0u8; (w * h * 4) as usize];
    let sw = p.width as i32;
    let sh = p.height as i32;
    for y in 0..h as i32 {
        let sy = (rect.top + y - at.top).clamp(0, sh - 1);
        let row = &p.data[(sy * sw * 4) as usize..][..(sw * 4) as usize];
        let to = &mut out[(y * w as i32 * 4) as usize..][..(w * 4) as usize];
        // What is there, in one go, and its edges before and after it.
        let first = (at.left - rect.left).clamp(0, w as i32);
        let last = (at.left + sw - rect.left).clamp(first, w as i32);
        let edge = |x: i32| {
            let sx = (rect.left + x - at.left).clamp(0, sw - 1) as usize * 4;
            [row[sx], row[sx + 1], row[sx + 2], row[sx + 3]]
        };
        for x in (0..first).chain(last..w as i32) {
            to[x as usize * 4..][..4].copy_from_slice(&edge(x));
        }
        if first < last {
            let from = (rect.left + first - at.left) as usize * 4;
            let n = (last - first) as usize * 4;
            to[first as usize * 4..][..n].copy_from_slice(&row[from..][..n]);
        }
    }
    Pixels {
        width: w,
        height: h,
        data: out,
    }
}

fn paste(dst: &mut Pixels, src: &Pixels, x: u32, y: u32) {
    for row in 0..src.height.min(dst.height.saturating_sub(y)) {
        let n = (src.width.min(dst.width.saturating_sub(x)) * 4) as usize;
        let s = (row * src.width * 4) as usize;
        let d = (((y + row) * dst.width + x) * 4) as usize;
        dst.data[d..d + n].copy_from_slice(&src.data[s..s + n]);
    }
}

/// Approximates a Gaussian blur of standard deviation `sigma` with three box blurs per axis.
pub fn blur(p: &mut Pixels, sigma: f32) {
    // Box width for n = 3 passes: sqrt(12 sigma^2 / n + 1).
    let width = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
    let radius = ((width - 1.0) / 2.0).round().max(1.0) as usize;
    let (w, h) = (p.width as usize, p.height as usize);
    let mut tmp = vec![0u8; p.data.len()];
    for _ in 0..3 {
        box_pass(&p.data, &mut tmp, w, h, radius, true);
        box_pass(&tmp, &mut p.data, w, h, radius, false);
    }
}

/// One box blur along rows (`horizontal`) or columns, with edge pixels repeated.
fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len, step, line_step) = if horizontal {
        (h, w, 4, w * 4)
    } else {
        (w, h, w * 4, 4)
    };
    let div = (2 * r + 1) as u32;
    for line in 0..lines {
        let base = line * line_step;
        let at = |i: isize| -> usize {
            let i = i.clamp(0, len as isize - 1) as usize;
            base + i * step
        };
        let mut sum = [0u32; 4];
        for i in -(r as isize)..=(r as isize) {
            let o = at(i);
            for c in 0..4 {
                sum[c] += src[o + c] as u32;
            }
        }
        for i in 0..len {
            let o = base + i * step;
            for c in 0..4 {
                dst[o + c] = (sum[c] / div) as u8;
            }
            let add = at(i as isize + r as isize + 1);
            let sub = at(i as isize - r as isize);
            for c in 0..4 {
                sum[c] = sum[c] + src[add + c] as u32 - src[sub + c] as u32;
            }
        }
    }
}

/// Scales color saturation around luminance (CSS `saturate()`); alpha is kept.
pub fn saturate(p: &mut Pixels, amount: f32) {
    for px in p.data.as_chunks_mut::<4>().0 {
        let (b, g, r) = (px[0] as f32, px[1] as f32, px[2] as f32);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let a = px[3] as f32;
        let f = |c: f32| (l + (c - l) * amount).clamp(0.0, a) as u8;
        px[0] = f(b);
        px[1] = f(g);
        px[2] = f(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, bgra: [u8; 4]) -> Pixels {
        Pixels {
            width: w,
            height: h,
            data: bgra.repeat((w * h) as usize),
        }
    }

    #[test]
    fn blur_keeps_a_uniform_image_uniform() {
        let mut p = solid(40, 12, [10, 120, 200, 255]);
        blur(&mut p, 6.0);
        assert!(
            p.data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|c| *c == [10, 120, 200, 255])
        );
    }

    #[test]
    fn blur_spreads_an_edge() {
        let mut p = solid(64, 1, [0, 0, 0, 255]);
        for x in 32..64 {
            p.data[x * 4..x * 4 + 3].copy_from_slice(&[255, 255, 255]);
        }
        blur(&mut p, 4.0);
        let at = |x: usize| p.data[x * 4];
        assert!(at(0) < 5 && at(63) > 250);
        assert!(at(30) > 40 && at(30) < 128 && at(33) > 128 && at(33) < 215);
    }

    #[test]
    fn saturate_leaves_grays_and_alpha_alone() {
        let mut p = solid(2, 1, [90, 90, 90, 255]);
        saturate(&mut p, 1.8);
        assert_eq!(&p.data[..4], &[90, 90, 90, 255]);
    }

    /// The glass of a part of the screen is the same whether more of the screen around it was
    /// blurred or only the margin.
    #[test]
    fn three_sigma_around_is_enough_to_blur() {
        for sigma in [4.0f32, 20.0, 25.0, 30.0, 37.5] {
            let margin = (3.0 * sigma).ceil() as u32;
            let (w, h) = (4 * margin + 40, 3);
            let mut wide = Pixels {
                width: w,
                height: h,
                data: (0..w * h * 4)
                    .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
                    .collect(),
            };
            let cut = |p: &Pixels, from: u32, n: u32| Pixels {
                width: n,
                height: p.height,
                data: (0..p.height)
                    .flat_map(|y| {
                        let at = ((y * p.width + from) * 4) as usize;
                        p.data[at..at + n as usize * 4].to_vec()
                    })
                    .collect(),
            };
            let mut narrow = cut(&wide, margin, 2 * margin + 40);
            blur(&mut wide, sigma);
            blur(&mut narrow, sigma);
            assert_eq!(
                cut(&wide, 2 * margin, 40).data,
                cut(&narrow, margin, 40).data,
                "{sigma}"
            );
        }
    }

    #[test]
    fn crop_repeats_edges_outside_the_strip() {
        let r = |left, top, right, bottom| PxRect {
            left,
            top,
            right,
            bottom,
        };
        let c = cut(
            &solid(4, 2, [1, 2, 3, 255]),
            r(10, 10, 14, 12),
            r(0, 0, 20, 20),
        );
        assert_eq!(c.data.len(), 20 * 20 * 4);
        assert!(
            c.data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [1, 2, 3, 255])
        );
        // Every pixel its own color.
        let p = Pixels {
            width: 4,
            height: 2,
            data: (0..32).collect(),
        };
        let px = |x: i32, y: i32| {
            let at = ((y.clamp(10, 11) - 10) * 4 + x.clamp(10, 13) - 10) as u8 * 4;
            [at, at + 1, at + 2, at + 3]
        };
        for rect in [
            r(10, 10, 14, 12),
            r(11, 11, 13, 12),
            r(8, 9, 16, 14),
            r(0, 0, 5, 5),
            r(20, 20, 23, 21),
            r(12, 5, 30, 11),
            r(2, 11, 12, 30),
        ] {
            let c = cut(&p, r(10, 10, 14, 12), rect);
            for y in rect.top..rect.bottom {
                for x in rect.left..rect.right {
                    let i = ((y - rect.top) * rect.width() + x - rect.left) as usize;
                    assert_eq!(c.data[i * 4..][..4], px(x, y), "{rect:?} {x} {y}");
                }
            }
        }
    }
}
