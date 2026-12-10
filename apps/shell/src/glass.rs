//! The dock's glass: the desktop wallpaper behind the bar, blurred and saturated.
//!
//! The dock reserves its band as an appbar, so maximized windows stop above it and what is
//! normally behind the bar is the wallpaper. Drawing the blurred wallpaper gives the frosted
//! look without capturing the screen and without a system backdrop (which does not apply to
//! layered windows). A window dragged under the bar is not reflected in the glass.

use crow_render::{Pixels, Renderer, kept};
use crow_win32::PxRect;
use crow_win32::monitor::MonitorRects;
use crow_win32::wallpaper::{self, Fit};

/// Blurred wallpaper for a part of the screen, in virtual-screen pixels.
pub struct Glass {
    strip: Pixels,
    left: i32,
    top: i32,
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
    /// Builds the glass for `band` (plus blur margin) on monitor `mon`. `sigma` is the blur in
    /// physical pixels; 0 gives the plain wallpaper.
    pub fn build(
        r: &Renderer,
        mon: MonitorRects,
        band: PxRect,
        sigma: f32,
        saturation: f32,
    ) -> Option<Glass> {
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
        let name = format!("glass-{},{}", m.left, m.top);
        let file = kept::stamp(wall.path.as_deref().unwrap_or_default());
        let key = format!("{wall:?} {file} {m:?} {band:?} {sigma} {saturation}");
        if let Some(strip) = kept::pixels(&name, &key) {
            return Some(Glass {
                strip,
                left: keep.left,
                top: keep.top,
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
        let all = Glass {
            strip,
            left: region.left,
            top: region.top,
        };
        if keep.width() <= 0 || keep.height() <= 0 {
            return Some(all);
        }
        let strip = all.crop(keep);
        let copy = strip.clone();
        let _ = std::thread::Builder::new().spawn(move || kept::keep(&name, &key, &copy));
        Some(Glass {
            strip,
            left: keep.left,
            top: keep.top,
        })
    }

    /// The glass under `rect` (virtual-screen pixels). Areas outside the strip repeat its
    /// nearest edge.
    pub fn crop(&self, rect: PxRect) -> Pixels {
        let (w, h) = (rect.width().max(0) as u32, rect.height().max(0) as u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        let sw = self.strip.width as i32;
        let sh = self.strip.height as i32;
        for y in 0..h as i32 {
            let sy = (rect.top + y - self.top).clamp(0, sh - 1);
            for x in 0..w as i32 {
                let sx = (rect.left + x - self.left).clamp(0, sw - 1);
                let s = ((sy * sw + sx) * 4) as usize;
                let d = ((y * w as i32 + x) * 4) as usize;
                out[d..d + 4].copy_from_slice(&self.strip.data[s..s + 4]);
            }
        }
        Pixels {
            width: w,
            height: h,
            data: out,
        }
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
        let g = Glass {
            strip: solid(4, 2, [1, 2, 3, 255]),
            left: 10,
            top: 10,
        };
        let c = g.crop(PxRect {
            left: 0,
            top: 0,
            right: 20,
            bottom: 20,
        });
        assert_eq!(c.data.len(), 20 * 20 * 4);
        assert!(
            c.data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [1, 2, 3, 255])
        );
    }
}
