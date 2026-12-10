//! Colors as numbers: the ways of writing one, their names, and how two go together.
//!
//! A way of writing is a pattern with PowerToys' parameters, such as `rgb(%Re, %Gr, %Bl)`:
//! <https://learn.microsoft.com/en-us/windows/powertoys/color-picker>
//! - Oklab: <https://bottosson.github.io/posts/oklab/>
//! - CIELAB and XYZ, by D65: <https://www.w3.org/TR/css-color-4/#color-conversion-code>
//! - contrast: <https://www.w3.org/TR/WCAG21/#dfn-contrast-ratio>

pub use crow_config::colors::Rgb;

use crate::names::NAMES;

type V = [f64; 3];

/// 0 to 1 each.
fn parts(c: Rgb) -> V {
    [c.0, c.1, c.2].map(|v| f64::from(v) / 255.0)
}

fn rgb(v: V) -> Rgb {
    let [r, g, b] = v.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    (r, g, b)
}

/// Without sRGB's curve.
fn linear(c: Rgb) -> V {
    parts(c).map(|v| match v <= 0.040_45 {
        true => v / 12.92,
        false => ((v + 0.055) / 1.055).powf(2.4),
    })
}

fn from_linear(v: V) -> V {
    v.map(|v| match v <= 0.003_130_8 {
        true => v * 12.92,
        false => 1.055 * v.powf(1.0 / 2.4) - 0.055,
    })
}

fn times(m: [V; 3], v: V) -> V {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Hue (degrees), saturation and value (0 to 1).
pub fn hsv(c: Rgb) -> V {
    let [r, g, b] = parts(c);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let d = most - least;
    let h = if d == 0.0 {
        0.0
    } else if most == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if most == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if most == 0.0 { 0.0 } else { d / most };
    [h, s, most]
}

pub fn from_hsv([h, s, v]: V) -> Rgb {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let [r, g, b] = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    rgb([r + v - c, g + v - c, b + v - c])
}

/// Hue (degrees), saturation and lightness (0 to 1).
pub fn hsl(c: Rgb) -> V {
    let [h, s, v] = hsv(c);
    let l = v * (1.0 - s / 2.0);
    let m = l.min(1.0 - l);
    [h, if m == 0.0 { 0.0 } else { (v - l) / m }, l]
}

/// Saturation and intensity (0 to 1).
fn hsi(c: Rgb) -> (f64, f64) {
    let [r, g, b] = parts(c);
    let i = (r + g + b) / 3.0;
    let s = if i == 0.0 {
        0.0
    } else {
        1.0 - r.min(g).min(b) / i
    };
    (s, i)
}

/// Cyan, magenta, yellow and black (0 to 1).
fn cmyk(c: Rgb) -> [f64; 4] {
    let [r, g, b] = parts(c);
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let of = |v: f64| (1.0 - v - k) / (1.0 - k);
    [of(r), of(g), of(b), k]
}

/// The hue in words of the natural color system: "R0", "B60".
fn natural_hue(h: f64) -> String {
    let h = h.rem_euclid(360.0);
    let sector = (h / 60.0) as usize % 6;
    let letter = ["R", "Y", "G", "C", "B", "M"][sector];
    format!("{letter}{:.0}", (h - sector as f64 * 60.0) / 60.0 * 100.0)
}

/// CIE XYZ, of D65, 0 to 1.
pub fn xyz(c: Rgb) -> V {
    const M: [V; 3] = [
        [0.412_456_4, 0.357_576_1, 0.180_437_5],
        [0.212_672_9, 0.715_152_2, 0.072_175_0],
        [0.019_333_9, 0.119_192_0, 0.950_304_1],
    ];
    times(M, linear(c))
}

pub fn lab(c: Rgb) -> V {
    let [x, y, z] = xyz(c);
    let f = |t: f64| match t > 216.0 / 24389.0 {
        true => t.cbrt(),
        false => (24389.0 / 27.0 * t + 16.0) / 116.0,
    };
    let (x, y, z) = (f(x / 0.950_47), f(y), f(z / 1.088_83));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

pub fn oklab(c: Rgb) -> V {
    const TO_LMS: [V; 3] = [
        [0.412_221_470_8, 0.536_332_536_3, 0.051_445_994_5],
        [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
        [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
    ];
    const TO_LAB: [V; 3] = [
        [0.210_454_255_3, 0.793_617_785_0, -0.004_072_046_8],
        [1.977_998_495_1, -2.428_592_205_0, 0.450_593_709_9],
        [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766_0],
    ];
    times(TO_LAB, times(TO_LMS, linear(c)).map(f64::cbrt))
}

/// `None` where no screen shows it.
fn from_oklab(v: V) -> Option<Rgb> {
    const TO_LMS: [V; 3] = [
        [1.0, 0.396_337_777_4, 0.215_803_757_3],
        [1.0, -0.105_561_345_8, -0.063_854_172_8],
        [1.0, -0.089_484_177_5, -1.291_485_548_0],
    ];
    const TO_RGB: [V; 3] = [
        [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
        [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
        [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_700_9],
    ];
    let l = times(TO_RGB, times(TO_LMS, v).map(|v| v * v * v));
    let fits = l.iter().all(|v| (-0.000_5..=1.000_5).contains(v));
    fits.then(|| rgb(from_linear(l.map(|v| v.clamp(0.0, 1.0)))))
}

/// The same color lighter or darker: `n` of them on either side of it, from dark to light.
pub fn shades(c: Rgb, n: usize) -> Vec<Rgb> {
    let [l, a, b] = oklab(c);
    let at = |to: f64| {
        // As colorful as there is at that lightness.
        (0..=20)
            .map(|i| 1.0 - f64::from(i) / 20.0)
            .find_map(|k| from_oklab([to, a * k, b * k]))
            .unwrap_or(c)
    };
    let n = n as i32;
    (-n..=n)
        .map(|i| match i {
            0 => c,
            i if i < 0 => at(l + l * 0.85 * f64::from(i) / f64::from(n)),
            i => at(l + (1.0 - l) * 0.85 * f64::from(i) / f64::from(n)),
        })
        .collect()
}

/// How light a color is to the eye, 0 to 1.
fn luminance(c: Rgb) -> f64 {
    let [r, g, b] = linear(c);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The contrast of two colors, 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// What a contrast is good for.
pub fn grade(contrast: f64) -> &'static str {
    match contrast {
        c if c >= 7.0 => "AAA: all text",
        c if c >= 4.5 => "AA: text",
        c if c >= 3.0 => "Only large text",
        _ => "Too little",
    }
}

/// White or black, whichever is read better on a color.
pub fn on(c: Rgb) -> Rgb {
    let (white, black) = ((255, 255, 255), (0, 0, 0));
    match contrast(c, white) >= contrast(c, black) {
        true => white,
        false => black,
    }
}

/// The name of the color that is nearest.
pub fn name(c: Rgb) -> &'static str {
    let me = oklab(c);
    let far = |n: &&(&str, u32)| {
        let o = oklab(of(n.1));
        (0..3).map(|i| (o[i] - me[i]).powi(2)).sum::<f64>()
    };
    let near = NAMES.iter().min_by(|a, b| far(a).total_cmp(&far(b)));
    near.map_or("", |n| n.0)
}

fn of(n: u32) -> Rgb {
    ((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

/// A number with so many places at most: "0.5", "1".
fn short(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    let s = match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.'),
        false => &s,
    };
    match s {
        "-0" => "0".into(),
        s => s.into(),
    }
}

/// A part of a color the way its letter says: b, h, H, x, X, f, F.
fn part(v: u8, how: char) -> Option<String> {
    let f = f64::from(v) / 255.0;
    Some(match how {
        'b' => v.to_string(),
        'h' => format!("{:x}", v / 16),
        'H' => format!("{:X}", v / 16),
        'x' => format!("{v:02x}"),
        'X' => format!("{v:02X}"),
        'f' => short(f, 2),
        'F' => {
            let s = short(f, 2);
            s.strip_prefix('0')
                .filter(|r| !r.is_empty())
                .unwrap_or(&s)
                .into()
        }
        _ => return None,
    })
}

/// What a parameter other than red, green, blue and alpha stands for.
fn value(code: &str, c: Rgb) -> Option<String> {
    let whole = |v: f64| format!("{:.0}", v.round().abs());
    let percent = |v: f64| whole(v * 100.0);
    let [h, s, v] = hsv(c);
    let [cy, ma, ye, bk] = cmyk(c);
    let two = |v: f64| short(v, 2);
    let chroma = |[l, a, b]: V| {
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        (l, a.hypot(b), if a.hypot(b) < 0.000_5 { 0.0 } else { hue })
    };
    Some(match code {
        "Cy" => percent(cy),
        "Ma" => percent(ma),
        "Ye" => percent(ye),
        "Bk" => percent(bk),
        // 359.6 is 0.
        "Hu" => format!("{}", h.round() as i64 % 360),
        "Si" => percent(hsi(c).0),
        "Sl" => percent(hsl(c)[1]),
        "Sb" => percent(s),
        "Br" | "Va" => percent(v),
        "In" => percent(hsi(c).1),
        "Hn" => natural_hue(h),
        "Ll" => percent(hsl(c)[2]),
        "Lc" => two(lab(c)[0]),
        "Ca" => two(lab(c)[1]),
        "Cb" => two(lab(c)[2]),
        "Wh" => percent((1.0 - s) * v),
        "Bn" => percent(1.0 - v),
        "Xv" => short(xyz(c)[0] * 100.0, 4),
        "Yv" => short(xyz(c)[1] * 100.0, 4),
        "Zv" => short(xyz(c)[2] * 100.0, 4),
        "Lo" => short(oklab(c)[0], 3),
        "Oa" => short(oklab(c)[1], 3),
        "Ob" => short(oklab(c)[2], 3),
        "Oc" => short(chroma(oklab(c)).1, 3),
        "Oh" => two(chroma(oklab(c)).2),
        // Red first, or blue first as Windows has it.
        "Dr" => (u32::from(c.0) << 16 | u32::from(c.1) << 8 | u32::from(c.2)).to_string(),
        "Dv" => (u32::from(c.2) << 16 | u32::from(c.1) << 8 | u32::from(c.0)).to_string(),
        "Na" => name(c).into(),
        _ => return None,
    })
}

/// The parameters of a pattern, for who writes one.
pub const HELP: [(&str, &str); 7] = [
    (
        "%Re %Gr %Bl",
        "red, green, blue; with x or X in hex, f 0 to 1",
    ),
    ("%Hu %Sl %Ll", "hue, saturation and lightness of HSL"),
    ("%Hu %Sb %Va", "hue, saturation and value of HSV"),
    ("%Cy %Ma %Ye %Bk", "cyan, magenta, yellow, black"),
    ("%Lo %Oa %Ob %Oc %Oh", "Oklab, and Oklch's chroma and hue"),
    ("%Lc %Ca %Cb", "CIELAB; %Xv %Yv %Zv: CIEXYZ"),
    (
        "%Dr %Dv %Na",
        "one number, red first or blue first; the name",
    ),
];

/// Writes a color by a pattern.
pub fn write(pattern: &str, c: Rgb) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(code) = rest.get(..2) else {
            out.push('%');
            continue;
        };
        let color = match code {
            "Re" => Some(c.0),
            "Gr" => Some(c.1),
            "Bl" => Some(c.2),
            "Al" => Some(255),
            _ => None,
        };
        if let Some(v) = color {
            rest = &rest[2..];
            let how = rest.chars().next().and_then(|h| part(v, h));
            match how {
                Some(s) => {
                    out.push_str(&s);
                    rest = &rest[1..];
                }
                None => out.push_str(&v.to_string()),
            }
        } else if let Some(s) = value(code, c) {
            out.push_str(&s);
            rest = &rest[2..];
        } else {
            out.push('%');
        }
    }
    out.push_str(rest);
    out
}

/// Reads a color as people write it: "#1e90ff", "0x1E90FF", "1e9", "rgb(30, 144, 255)",
/// "30 144 255", "hsl(210, 100%, 56%)" or "dodger blue".
pub fn read(text: &str) -> Option<Rgb> {
    let t = text.trim().to_lowercase();
    let squeezed = |s: &str| s.replace([' ', '-', '_'], "").to_lowercase();
    if let Some(n) = NAMES.iter().find(|n| squeezed(n.0) == squeezed(&t)) {
        return Some(of(n.1));
    }
    let digits = t.trim_start_matches('#').trim_start_matches("0x");
    if let Ok(n) = u32::from_str_radix(digits, 16) {
        match digits.len() {
            6 => return Some(of(n)),
            8 => return Some(of(n & 0x00FF_FFFF)), // with its alpha first
            3 => {
                let one = |k: u32| ((n >> k) as u8 & 15) * 17;
                return Some((one(8), one(4), one(0)));
            }
            _ => {}
        }
    }
    let numbers: Vec<f64> = t
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|n| n.parse().ok())
        .collect();
    let [a, b, c, ..] = *numbers.as_slice() else {
        return None;
    };
    let (b1, c1) = ((b / 100.0).min(1.0), (c / 100.0).min(1.0));
    if t.starts_with("hsl") {
        let v = c1 + b1 * c1.min(1.0 - c1);
        let s = if v == 0.0 { 0.0 } else { 2.0 * (1.0 - c1 / v) };
        return Some(from_hsv([a, s, v]));
    }
    if t.starts_with("hsv") || t.starts_with("hsb") {
        return Some(from_hsv([a, b1, c1]));
    }
    let fits = [a, b, c].iter().all(|v| *v <= 255.0);
    let plain = t.starts_with("rgb") || t.starts_with(|c: char| c.is_ascii_digit() || c == '(');
    (fits && plain).then(|| (a.round() as u8, b.round() as u8, c.round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crow_config::colors::FORMATS;

    const DODGER: Rgb = (30, 144, 255);

    fn as_format(name: &str, c: Rgb) -> String {
        let f = FORMATS.iter().find(|f| f.0 == name).unwrap();
        write(f.1, c)
    }

    /// By the W3C's and Oklab's own examples and color.org's tables.
    #[test]
    fn every_format() {
        for (name, says) in [
            ("HEX", "#1E90FF"),
            ("RGB", "rgb(30, 144, 255)"),
            ("HSL", "hsl(210, 100%, 56%)"),
            ("HSV", "hsv(210, 88%, 100%)"),
            ("HSB", "hsb(210, 88%, 100%)"),
            ("CMYK", "cmyk(88%, 44%, 0%, 0%)"),
            ("HSI", "hsi(210, 79%, 56%)"),
            ("HWB", "hwb(210, 12%, 0%)"),
            ("NCol", "C49, 12%, 0%"),
            ("VEC4", "(0.12f, 0.56f, 1f, 1f)"),
            ("Decimal", "16748574"),
            ("HEX Int", "0xFF1E90FF"),
        ] {
            assert_eq!(as_format(name, DODGER), says, "{name}");
        }
        assert_eq!(as_format("Decimal", (255, 0, 0)), "255");
        assert_eq!(
            as_format("Oklch", (255, 0, 0)),
            "oklch(0.628, 0.258, 29.23)"
        );
        assert_eq!(
            as_format("Oklab", (255, 0, 0)),
            "oklab(0.628, 0.225, 0.126)"
        );
        assert_eq!(
            as_format("Oklab", (0, 255, 0)),
            "oklab(0.866, -0.234, 0.179)"
        );
        assert_eq!(
            as_format("Oklab", (0, 0, 255)),
            "oklab(0.452, -0.032, -0.312)"
        );
        assert_eq!(as_format("Oklab", (255, 255, 255)), "oklab(1, 0, 0)");
        assert_eq!(as_format("Oklch", (128, 128, 128)), "oklch(0.6, 0, 0)");
        // Bruce Lindbloom's figures of sRGB's own red and blue.
        assert_eq!(
            as_format("CIELAB", (255, 0, 0)),
            "CIELab(53.24, 80.09, 67.2)"
        );
        assert_eq!(
            as_format("CIELAB", (0, 0, 255)),
            "CIELab(32.3, 79.19, -107.86)"
        );
        assert_eq!(
            as_format("CIEXYZ", (255, 0, 0)),
            "XYZ(41.2456, 21.2673, 1.9334)"
        );
        assert_eq!(as_format("CIELAB", (255, 255, 255)), "CIELab(100, 0, 0)");
        assert_eq!(
            as_format("CIEXYZ", (255, 255, 255)),
            "XYZ(95.047, 100, 108.883)"
        );
        assert_eq!(as_format("CIELAB", (0, 0, 0)), "CIELab(0, 0, 0)");
        assert_eq!(as_format("CMYK", (0, 0, 0)), "cmyk(0%, 0%, 0%, 100%)");
        assert_eq!(as_format("HSI", (0, 0, 0)), "hsi(0, 0%, 0%)");
        assert_eq!(as_format("NCol", (255, 0, 0)), "R0, 0%, 0%");
    }

    #[test]
    fn patterns() {
        let w = |p| write(p, DODGER);
        assert_eq!(w("%Rex%Grx%Blx"), "1e90ff");
        assert_eq!(w("%ReH%GrH"), "19");
        assert_eq!(w("%Ref %ReF %BlF"), "0.12 .12 1");
        assert_eq!(w("%Na: %Reb!"), "Dodger blue: 30!");
        assert_eq!(w("%Dr %Dv"), "2003199 16748574");
        // What is no parameter stays.
        assert_eq!(w("100% %Zz %"), "100% %Zz %");
        assert_eq!(w("é%"), "é%");
        assert_eq!(w("%é%Re"), "%é30");
        assert_eq!(w(""), "");
    }

    #[test]
    fn names_are_the_nearest() {
        assert_eq!(name(DODGER), "Dodger blue");
        assert_eq!(name((31, 145, 254)), "Dodger blue");
        assert_eq!(name((0, 0, 0)), "Black");
        assert_eq!(name((254, 254, 254)), "White");
        assert_eq!(name((255, 0, 0)), "Red");
    }

    #[test]
    fn written_colors_are_read() {
        for t in [
            "#1e90ff",
            "1E90FF",
            "0x1E90FF",
            "0xFF1E90FF",
            "rgb(30, 144, 255)",
            "30 144 255",
            "(30,144,255)",
            "dodgerblue",
            "Dodger Blue",
        ] {
            assert_eq!(read(t), Some(DODGER), "{t}");
        }
        assert_eq!(read("#f0a"), Some((255, 0, 170)));
        assert_eq!(read("hsl(0, 100%, 50%)"), Some((255, 0, 0)));
        assert_eq!(read("hsv(120, 100%, 100%)"), Some((0, 255, 0)));
        for t in ["", "#12", "300 0 0", "12 13", "nothing", "x 1 2 3"] {
            assert_eq!(read(t), None, "{t}");
        }
    }

    #[test]
    fn there_and_back() {
        for c in [
            DODGER,
            (0, 0, 0),
            (255, 255, 255),
            (12, 200, 77),
            (200, 3, 190),
        ] {
            assert_eq!(from_hsv(hsv(c)), c);
            assert_eq!(from_oklab(oklab(c)), Some(c));
            let s = shades(c, 4);
            assert_eq!((s.len(), s[4]), (9, c));
            let l: Vec<f64> = s.iter().map(|c| luminance(*c)).collect();
            assert!(l.is_sorted(), "{s:?}");
        }
    }

    #[test]
    fn contrasts() {
        let (w, b) = ((255, 255, 255), (0, 0, 0));
        assert!((contrast(w, b) - 21.0).abs() < 0.001);
        assert!((contrast(w, w) - 1.0).abs() < 0.001);
        // The well-known gray that just passes.
        assert!((contrast(w, (118, 118, 118)) - 4.54).abs() < 0.01);
        assert_eq!(grade(contrast(w, (118, 118, 118))), "AA: text");
        assert_eq!(on((255, 255, 0)), b);
        assert_eq!(on((0, 0, 128)), w);
    }
}
