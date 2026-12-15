//! Where the picture goes in the window: its shape (as the film says, or as chosen), cropped,
//! turned, fitted or filling, or at a size of its own. Pure; unit tested.

/// The shape the picture is shown in.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Aspect {
    /// As the film says (its pixels' shape).
    #[default]
    Auto,
    /// Width by height.
    Ratio(f32),
    /// As the window is.
    Stretch,
}

pub const ASPECTS: [(&str, Aspect); 6] = [
    ("Automatic", Aspect::Auto),
    ("16:9", Aspect::Ratio(16.0 / 9.0)),
    ("4:3", Aspect::Ratio(4.0 / 3.0)),
    ("21:9", Aspect::Ratio(21.0 / 9.0)),
    ("1:1", Aspect::Ratio(1.0)),
    ("Stretch to the window", Aspect::Stretch),
];

/// Crops: none, or to a shape.
pub const CROPS: [(&str, Option<f32>); 6] = [
    ("None", None),
    ("16:9", Some(16.0 / 9.0)),
    ("4:3", Some(4.0 / 3.0)),
    ("1.85:1", Some(1.85)),
    ("2.39:1", Some(2.39)),
    ("1:1", Some(1.0)),
];

/// How large the picture is.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Zoom {
    /// All of it, as large as the window lets it be.
    #[default]
    Fit,
    /// The whole window, what reaches past it cut off.
    Fill,
    /// Its own pixels times this.
    Scale(f32),
}

pub const ZOOMS: [(&str, Zoom); 6] = [
    ("Fit to the window", Zoom::Fit),
    ("Fill the window", Zoom::Fill),
    ("Quarter size", Zoom::Scale(0.25)),
    ("Half size", Zoom::Scale(0.5)),
    ("Original size", Zoom::Scale(1.0)),
    ("Double size", Zoom::Scale(2.0)),
];

/// What is chosen for the picture.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct View {
    pub aspect: Aspect,
    pub crop: Option<f32>,
    pub zoom: Zoom,
    /// Quarter turns clockwise, besides what the film says.
    pub turn: u32,
    pub mirror: bool,
    pub flip: bool,
}

/// The picture: its pixels, the shape of a pixel, and the turn the film asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Source {
    pub width: u32,
    pub height: u32,
    pub sar: Option<(i32, i32)>,
    /// Quarter turns clockwise.
    pub turn: u32,
}

/// Where the picture goes: left, top, width, height in pixels of `area`, and what of it is
/// shown (left, top, right, bottom of 1), and the quarter turns.
pub fn fit(area: (f32, f32), src: &Source, view: &View) -> ([f32; 4], [f32; 4], u32) {
    let (aw, ah) = (area.0.max(1.0), area.1.max(1.0));
    let (w, h) = (src.width.max(1) as f32, src.height.max(1) as f32);
    let sar = src
        .sar
        .filter(|(n, d)| *n > 0 && *d > 0)
        .map_or(1.0, |(n, d)| n as f32 / d as f32);
    let turn = (src.turn + view.turn) % 4;
    let sideways = turn % 2 == 1;
    let mut dar = match view.aspect {
        Aspect::Auto => w * sar / h,
        Aspect::Ratio(r) => r,
        // The window's shape, as the picture will lie in it.
        Aspect::Stretch if sideways => ah / aw,
        Aspect::Stretch => aw / ah,
    };
    let mut crop = [0.0, 0.0, 1.0, 1.0];
    if let Some(c) = view.crop
        && c > 0.0
    {
        if dar > c {
            let keep = c / dar;
            crop[0] = (1.0 - keep) / 2.0;
            crop[2] = 1.0 - crop[0];
        } else {
            let keep = dar / c;
            crop[1] = (1.0 - keep) / 2.0;
            crop[3] = 1.0 - crop[1];
        }
        dar = c;
    }
    // As it lies on the screen.
    let shown = if sideways { 1.0 / dar } else { dar };
    let (dw, dh) = match view.zoom {
        Zoom::Fit if aw / ah > shown => (ah * shown, ah),
        Zoom::Fit => (aw, aw / shown),
        Zoom::Fill if aw / ah > shown => (aw, aw / shown),
        Zoom::Fill => (ah * shown, ah),
        Zoom::Scale(z) => {
            let tall = if sideways { w * sar } else { h };
            let tall = tall * (crop[3] - crop[1]).max(0.01) * z;
            (tall * shown, tall)
        }
    };
    let dest = [(aw - dw) / 2.0, (ah - dh) / 2.0, dw, dh];
    (dest, crop, turn)
}

/// The quarter turns a film's rotation (degrees clockwise) asks for.
pub fn quarter_turns(degrees: f64) -> u32 {
    ((degrees / 90.0).round() as i64).rem_euclid(4) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Source = Source {
        width: 1920,
        height: 1080,
        sar: None,
        turn: 0,
    };

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
    }

    #[test]
    fn fits_fills_and_keeps_its_size() {
        let v = View::default();
        // Wider window: bars at the sides.
        let (d, c, _) = fit((2000.0, 1000.0), &HD, &v);
        assert!(close(d, [111.11, 0.0, 1777.78, 1000.0]), "{d:?}");
        assert_eq!(c, [0.0, 0.0, 1.0, 1.0]);
        let fill = View {
            zoom: Zoom::Fill,
            ..v
        };
        let (d, ..) = fit((2000.0, 1000.0), &HD, &fill);
        assert!(close(d, [0.0, -62.5, 2000.0, 1125.0]), "{d:?}");
        let one = View {
            zoom: Zoom::Scale(1.0),
            ..v
        };
        let (d, ..) = fit((800.0, 600.0), &HD, &one);
        assert!(close(d, [-560.0, -240.0, 1920.0, 1080.0]), "{d:?}");
    }

    #[test]
    fn shapes_crops_and_turns() {
        // DVD: 720x480 with wide pixels is 16:9.
        let dvd = Source {
            width: 720,
            height: 480,
            sar: Some((32, 27)),
            turn: 0,
        };
        let (d, ..) = fit((1600.0, 900.0), &dvd, &View::default());
        assert!(close(d, [0.0, 0.0, 1600.0, 900.0]), "{d:?}");
        let four = View {
            aspect: Aspect::Ratio(4.0 / 3.0),
            ..View::default()
        };
        let (d, ..) = fit((1600.0, 900.0), &dvd, &four);
        assert!(close(d, [200.0, 0.0, 1200.0, 900.0]), "{d:?}");
        // 16:9 cropped to 4:3: an eighth off each side.
        let crop = View {
            crop: Some(4.0 / 3.0),
            ..View::default()
        };
        let (_, c, _) = fit((1600.0, 900.0), &HD, &crop);
        assert!(close(c, [0.125, 0.0, 0.875, 1.0]), "{c:?}");
        // A phone's film, turned: tall.
        let phone = Source { turn: 1, ..HD };
        let (d, _, t) = fit((1600.0, 900.0), &phone, &View::default());
        assert_eq!(t, 1);
        assert!(close(d, [546.88, 0.0, 506.25, 900.0]), "{d:?}");
        assert_eq!(quarter_turns(90.0), 1);
        assert_eq!(quarter_turns(-90.0), 3);
        assert_eq!(quarter_turns(180.0), 2);
    }
}
