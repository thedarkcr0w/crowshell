//! Working out what was typed.
//!
//! `+ − × ÷ ^ mod`, brackets (the last ones may be left out), `50 + 10%`, `5!`, `√9`, `3²`,
//! `sin 30`, `2π`, `ans`. [`bits`] is the programmer's: whole numbers of 8 to 64 bits, in any
//! base, with `and or xor not << >>`.

use crate::number::Num;

/// What angles are in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Angle {
    Degrees,
    Radians,
}

/// Why there is no answer (yet).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wrong {
    /// Something is still missing.
    Unfinished,
    Zero,
    TooLarge,
    /// The root of something below zero, and such.
    Undefined,
}

impl Wrong {
    pub fn text(self) -> &'static str {
        match self {
            Wrong::Unfinished => "",
            Wrong::Zero => "Can't divide by zero",
            Wrong::TooLarge => "Too large",
            Wrong::Undefined => "Not defined",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'a> {
    Num(&'a str),
    Op(char),
    Name(&'a str),
}

fn tokens(s: &str) -> Option<Vec<Tok<'_>>> {
    let mut v = Vec::new();
    let mut rest = s.trim_start();
    while let Some(c) = rest.chars().next() {
        let n = if c.is_ascii_digit() || c == '.' {
            let digits = |s: &str| {
                s.find(|c: char| !c.is_ascii_digit() && c != '.')
                    .unwrap_or(s.len())
            };
            let mut n = digits(rest);
            // An exponent: "e", a sign, digits. (2e alone is twice the number e.)
            if let Some(e) = rest[n..].strip_prefix(['e', 'E']) {
                let d = e.strip_prefix(['+', '-', '−']).unwrap_or(e);
                let k = d.find(|c: char| !c.is_ascii_digit()).unwrap_or(d.len());
                if k > 0 {
                    n = rest.len() - d.len() + k;
                }
            }
            v.push(Tok::Num(&rest[..n]));
            n
        } else if c.is_alphabetic() {
            let n = rest
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(rest.len());
            v.push(Tok::Name(&rest[..n]));
            n
        } else {
            let op = match c {
                '×' | '·' | '*' => '*',
                '÷' | '/' => '/',
                '−' | '–' | '-' => '-',
                '+' | '^' | '(' | ')' | '%' | '!' | '√' | '∛' | '²' | '³' | '°' => c,
                _ => return None,
            };
            v.push(Tok::Op(op));
            c.len_utf8()
        };
        rest = rest[n..].trim_start();
    }
    Some(v)
}

struct Parser<'a> {
    t: Vec<Tok<'a>>,
    i: usize,
    angle: Angle,
    ans: Num,
    /// What x is, in a function.
    x: Option<Num>,
    depth: usize,
}

type Res = Result<Num, Wrong>;

/// The answer, and whether there was anything to work out.
pub fn eval(s: &str, angle: Angle, ans: Num) -> Result<(Num, bool), Wrong> {
    let s = s.replace(',', ".").replace(['\u{202F}', '\u{A0}', '_'], "");
    let t = tokens(&s).ok_or(Wrong::Unfinished)?;
    let sum = t.len() > 1;
    let mut p = Parser {
        t,
        i: 0,
        angle,
        ans,
        x: None,
        depth: 0,
    };
    let v = p.sum()?;
    if p.i < p.t.len() {
        return Err(Wrong::Unfinished);
    }
    if v.f64().is_finite() {
        Ok((v, sum))
    } else {
        Err(Wrong::TooLarge)
    }
}

/// A function of x, such as "2 sin x"; angles are in radians.
pub struct Function {
    text: String,
}

/// The function that was typed, if it is one.
pub fn function(s: &str) -> Option<Function> {
    let text = s.replace(',', ".").replace(['\u{202F}', '\u{A0}', '_'], "");
    let f = Function { text };
    // Where one thing is not defined, another may be missing: so more than one place.
    let tries = [0.7, 1.0, 2.0, 0.0, -0.7, 45.0];
    let mut p = f.parser()?;
    let fine = |x| !matches!(p.at(x), Err(Wrong::Unfinished));
    tries.into_iter().all(fine).then_some(f)
}

impl Function {
    fn parser(&self) -> Option<Parser<'_>> {
        Some(Parser {
            t: tokens(&self.text).filter(|t| !t.is_empty())?,
            i: 0,
            angle: Angle::Radians,
            ans: Num::ZERO,
            x: None,
            depth: 0,
        })
    }

    /// What it is at a place; not a number where it is not defined.
    pub fn sampler(&self) -> impl FnMut(f64) -> f64 + '_ {
        let mut p = self.parser();
        move |x| {
            let v = p.as_mut().and_then(|p| p.at(x).ok());
            v.map_or(f64::NAN, Num::f64)
        }
    }
}

impl<'a> Parser<'a> {
    /// All of it, with x being this.
    fn at(&mut self, x: f64) -> Res {
        (self.i, self.depth) = (0, 0);
        self.x = Some(Num::Real(x));
        let v = self.sum()?;
        if self.i < self.t.len() {
            return Err(Wrong::Unfinished);
        }
        Ok(v)
    }

    fn peek(&self) -> Option<Tok<'a>> {
        self.t.get(self.i).copied()
    }

    fn op(&mut self, c: char) -> bool {
        let yes = self.peek() == Some(Tok::Op(c));
        self.i += usize::from(yes);
        yes
    }

    /// Nobody means it when it goes that deep (and it takes stack).
    fn deeper(&mut self) -> Result<(), Wrong> {
        self.depth += 1;
        if self.depth > 100 {
            return Err(Wrong::Unfinished);
        }
        Ok(())
    }

    fn sum(&mut self) -> Res {
        self.deeper()?;
        let (mut v, _) = self.product()?;
        loop {
            let minus = match self.peek() {
                Some(Tok::Op('+')) => false,
                Some(Tok::Op('-')) => true,
                _ => break,
            };
            self.i += 1;
            let (r, percent) = self.product()?;
            // 50 + 10%: ten percent of the fifty.
            let r = if percent { v.mul(r) } else { r };
            v = if minus { v.sub(r) } else { v.add(r) };
        }
        self.depth -= 1;
        Ok(v)
    }

    /// Also whether it was one number with a "%".
    fn product(&mut self) -> Result<(Num, bool), Wrong> {
        let (mut v, mut percent) = self.sign()?;
        loop {
            match self.peek() {
                Some(Tok::Op('*')) => {
                    self.i += 1;
                    v = v.mul(self.sign()?.0);
                }
                Some(Tok::Op('/')) => {
                    self.i += 1;
                    v = v.div(self.sign()?.0).ok_or(Wrong::Zero)?;
                }
                Some(Tok::Name("mod")) => {
                    self.i += 1;
                    v = v.modulo(self.sign()?.0).ok_or(Wrong::Zero)?;
                }
                // Two things next to each other: 2π, 3(4+5).
                Some(Tok::Num(_) | Tok::Name(_) | Tok::Op('(' | '√' | '∛')) => {
                    v = v.mul(self.power()?.0);
                }
                _ => return Ok((v, percent)),
            }
            percent = false;
        }
    }

    fn sign(&mut self) -> Result<(Num, bool), Wrong> {
        let mut minus = false;
        loop {
            if self.op('-') {
                minus = !minus;
            } else if !self.op('+') {
                break;
            }
        }
        let (v, p) = self.power()?;
        Ok((if minus { v.neg() } else { v }, p))
    }

    fn power(&mut self) -> Result<(Num, bool), Wrong> {
        let (v, percent) = self.postfix()?;
        if self.op('^') {
            self.deeper()?;
            let (e, _) = self.sign()?;
            self.depth -= 1;
            let x = v.pow(e).ok_or(if v.is_zero() {
                Wrong::Zero
            } else if v.f64() < 0.0 && e.whole().is_none() {
                Wrong::Undefined
            } else {
                Wrong::TooLarge
            })?;
            return Ok((x, false));
        }
        Ok((v, percent))
    }

    fn postfix(&mut self) -> Result<(Num, bool), Wrong> {
        let mut v = self.atom()?;
        let mut percent = false;
        loop {
            if self.op('!') {
                v = factorial(v)?;
            } else if self.op('%') {
                v = v.mul(Num::Exact(1, 100));
                percent = true;
            } else if self.op('²') {
                v = v.mul(v);
            } else if self.op('³') {
                v = v.mul(v).mul(v);
            } else if self.op('°') {
                if self.angle == Angle::Radians {
                    v = Num::Real(v.f64().to_radians());
                }
            } else {
                return Ok((v, percent));
            }
        }
    }

    fn atom(&mut self) -> Res {
        let t = self.peek().ok_or(Wrong::Unfinished)?;
        self.i += 1;
        match t {
            Tok::Num(s) => Num::parse(&s.replace('−', "-")).ok_or(Wrong::Unfinished),
            Tok::Op('(') => {
                let v = self.sum()?;
                // Brackets at the end close by themselves.
                if !self.op(')') && self.i < self.t.len() {
                    return Err(Wrong::Unfinished);
                }
                Ok(v)
            }
            Tok::Op('√' | '∛') => {
                self.deeper()?;
                let v = self.postfix()?.0;
                self.depth -= 1;
                match t {
                    Tok::Op('√') => v.sqrt().ok_or(Wrong::Undefined),
                    _ => Ok(clean(v.f64().cbrt())),
                }
            }
            Tok::Name(n) => {
                self.deeper()?;
                let v = self.name(n)?;
                self.depth -= 1;
                Ok(v)
            }
            Tok::Op(_) => Err(Wrong::Unfinished),
        }
    }

    fn name(&mut self, n: &str) -> Res {
        use std::f64::consts;
        match n {
            "π" | "pi" => return Ok(Num::Real(consts::PI)),
            "e" => return Ok(Num::Real(consts::E)),
            "ans" | "Ans" => return Ok(self.ans),
            "x" | "X" => return self.x.ok_or(Wrong::Unfinished),
            _ => {}
        }
        let known = [
            "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "asinh", "acosh",
            "atanh", "ln", "log", "sqrt", "cbrt", "abs", "exp", "floor", "ceil", "round",
        ];
        if !known.contains(&n) {
            return Err(Wrong::Unfinished);
        }
        let v = self.power()?.0;
        let x = v.f64();
        let deg = self.angle == Angle::Degrees;
        let turn = |x: f64| if deg { x.to_radians() } else { x };
        let back = |x: f64| if deg { x.to_degrees() } else { x };
        let y = match n {
            "sin" | "cos" | "tan" => {
                // The ones everybody knows, exactly.
                if deg && let Some(y) = known_angle(n, v) {
                    return y;
                }
                let y = match n {
                    "sin" => turn(x).sin(),
                    "cos" => turn(x).cos(),
                    _ => turn(x).tan(),
                };
                // Half a turn in radians is not quite one.
                if y.abs() < 1e-15 { 0.0 } else { y }
            }
            "asin" => back(x.asin()),
            "acos" => back(x.acos()),
            "atan" => back(x.atan()),
            "sinh" => x.sinh(),
            "cosh" => x.cosh(),
            "tanh" => x.tanh(),
            "asinh" => x.asinh(),
            "acosh" => x.acosh(),
            "atanh" => x.atanh(),
            "ln" => x.ln(),
            "log" => x.log10(),
            "sqrt" => return v.sqrt().ok_or(Wrong::Undefined),
            "cbrt" => x.cbrt(),
            "abs" => return Ok(if x < 0.0 { v.neg() } else { v }),
            "exp" => x.exp(),
            "floor" => return Ok(v.floor(false)),
            "ceil" => return Ok(v.neg().floor(false).neg()),
            _ => return Ok(v.floor(true)),
        };
        if y.is_nan() || y.is_infinite() && n != "exp" {
            return Err(Wrong::Undefined);
        }
        Ok(clean(y))
    }
}

/// What differs from a whole number by a hair is that number.
fn clean(v: f64) -> Num {
    let r = v.round();
    if r != 0.0 && ((v - r) / r).abs() < 1e-14 {
        Num::real(r)
    } else {
        Num::real(v)
    }
}

fn known_angle(n: &str, deg: Num) -> Option<Res> {
    let d = deg.whole()?.rem_euclid(360);
    let sin = |d: i128| match d.rem_euclid(360) {
        0 | 180 => Some(Num::ZERO),
        30 | 150 => Some(Num::Exact(1, 2)),
        90 => Some(Num::int(1)),
        210 | 330 => Some(Num::Exact(-1, 2)),
        270 => Some(Num::int(-1)),
        _ => None,
    };
    Some(match n {
        "sin" => Ok(sin(d)?),
        "cos" => Ok(sin(d + 90)?),
        _ => match d % 180 {
            0 => Ok(Num::ZERO),
            45 => Ok(Num::int(1)),
            135 => Ok(Num::int(-1)),
            90 => Err(Wrong::Undefined),
            _ => return None,
        },
    })
}

fn factorial(v: Num) -> Res {
    let n = v.whole().filter(|n| *n >= 0).ok_or(Wrong::Undefined)?;
    if n > 170 {
        return Err(Wrong::TooLarge);
    }
    let mut x = Num::int(1);
    for i in 2..=n {
        x = x.mul(Num::int(i));
    }
    Ok(x)
}

// --- The programmer's -----------------------------------------------------------------------

/// `v` cut to so many bits, the topmost one its sign.
pub fn wrap(v: i128, bits: u32) -> i64 {
    let shift = 64 - bits;
    (((v as u64) << shift) as i64) >> shift
}

/// The bits of `v`, without the sign ones above them.
pub fn unsigned(v: i64, bits: u32) -> u64 {
    if bits >= 64 {
        v as u64
    } else {
        v as u64 & ((1 << bits) - 1)
    }
}

pub fn in_base(v: i64, base: u32, bits: u32) -> String {
    let u = unsigned(v, bits);
    match base {
        16 => format!("{u:X}"),
        8 => format!("{u:o}"),
        2 => format!("{u:b}"),
        _ => v.to_string(),
    }
}

struct Bits<'a> {
    s: &'a [u8],
    i: usize,
    base: u32,
    bits: u32,
    ans: i64,
    depth: usize,
}

/// The answer to something typed in base `base`.
pub fn bits(s: &str, base: u32, bits: u32, ans: i64) -> Result<(i64, bool), Wrong> {
    let s: String = s
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{202F}')
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            c => c,
        })
        .collect();
    // Words would look like hexadecimal digits: they are signs from here on.
    let s = s
        .replace("ans", "$")
        .replace("and", "&")
        .replace("xor", "^")
        .replace("not", "~")
        .replace("or", "|")
        .replace("mod", "%")
        .replace("<<", "<")
        .replace(">>", ">");
    if !s.is_ascii() {
        return Err(Wrong::Unfinished);
    }
    let mut p = Bits {
        s: s.as_bytes(),
        i: 0,
        base,
        bits,
        ans,
        depth: 0,
    };
    let v = p.level(0)?;
    if p.i < p.s.len() {
        return Err(Wrong::Unfinished);
    }
    let sum = s.bytes().any(|c| !c.is_ascii_alphanumeric());
    Ok((v, sum))
}

impl Bits<'_> {
    /// From what binds least: or, xor, and, shifts, sums, products.
    fn level(&mut self, n: usize) -> Result<i64, Wrong> {
        const OPS: [&[u8]; 6] = [b"|", b"^", b"&", b"<>", b"+-", b"*/%"];
        let Some(ops) = OPS.get(n) else {
            return self.atom();
        };
        let mut v = i128::from(self.level(n + 1)?);
        while let Some(&c) = self.s.get(self.i).filter(|c| ops.contains(c)) {
            self.i += 1;
            let r = i128::from(self.level(n + 1)?);
            let shift = || u32::try_from(r).ok().filter(|r| *r < self.bits);
            v = match c {
                b'|' => v | r,
                b'^' => v ^ r,
                b'&' => v & r,
                b'<' => shift().map_or(0, |r| v << r),
                b'>' => shift().map_or(if v < 0 { -1 } else { 0 }, |r| v >> r),
                b'+' => v + r,
                b'-' => v - r,
                b'*' => v * r,
                b'/' if r != 0 => v / r,
                b'%' if r != 0 => v % r,
                _ => return Err(Wrong::Zero),
            };
            v = i128::from(wrap(v, self.bits));
        }
        Ok(wrap(v, self.bits))
    }

    fn atom(&mut self) -> Result<i64, Wrong> {
        let c = *self.s.get(self.i).ok_or(Wrong::Unfinished)?;
        self.i += 1;
        self.depth += 1;
        if self.depth > 100 {
            return Err(Wrong::Unfinished);
        }
        let v = self.one(c);
        self.depth -= 1;
        v
    }

    fn one(&mut self, c: u8) -> Result<i64, Wrong> {
        match c {
            b'-' => Ok(wrap(-i128::from(self.atom()?), self.bits)),
            b'+' => self.atom(),
            b'~' => Ok(wrap(i128::from(!self.atom()?), self.bits)),
            b'$' => Ok(wrap(i128::from(self.ans), self.bits)),
            b'(' => {
                let v = self.level(0)?;
                match self.s.get(self.i) {
                    Some(b')') => self.i += 1,
                    None => {}
                    _ => return Err(Wrong::Unfinished),
                }
                Ok(v)
            }
            _ => {
                self.i -= 1;
                let mut v: i128 = 0;
                let start = self.i;
                while let Some(d) = self
                    .s
                    .get(self.i)
                    .and_then(|&c| (c as char).to_digit(self.base))
                {
                    v = v * i128::from(self.base) + i128::from(d);
                    if v >= 1 << 64 {
                        return Err(Wrong::TooLarge);
                    }
                    self.i += 1;
                }
                if self.i == start {
                    return Err(Wrong::Unfinished);
                }
                Ok(wrap(v, self.bits))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_answers() {
        for (s, want) in [
            ("2+3*4", "14"),
            ("(2+3)*4", "20"),
            ("-2^2", "-4"),
            ("(-2)^2", "4"),
            ("2^-2", "0.25"),
            ("2^3^2", "512"),
            ("--5", "5"),
            ("-+-5", "5"),
            ("5--3", "8"),
            ("2*-3", "-6"),
            ("6/2(1+2)", "9"),
            ("1/3+1/3+1/3", "1"),
            ("0.1*3", "0.3"),
            ("1/3", "0.3333333333333333"),
            ("10/4", "2.5"),
            ("100+10%", "110"),
            ("100-10%", "90"),
            ("200*15%", "30"),
            ("50/20%", "250"),
            ("5!", "120"),
            ("0!", "1"),
            ("20!", "2432902008176640000"),
            ("3!!", "720"),
            ("2^10", "1024"),
            ("2^64", "18446744073709551616"),
            ("2^0.5", "1.4142135623731"),
            ("√16", "4"),
            ("√√16", "2"),
            ("3√4", "6"),
            ("∛27", "3"),
            ("∛(1e-48)", "1e-16"),
            ("7 mod 3", "1"),
            ("-7 mod 3", "2"),
            ("0.3 mod 0.1", "0"),
            ("sin 30", "0.5"),
            ("cos 60", "0.5"),
            ("tan 45", "1"),
            ("sin 180", "0"),
            ("cos 90", "0"),
            ("asin 1", "90"),
            ("atan 1", "45"),
            ("ln e", "1"),
            ("log 1000", "3"),
            ("log 2", "0.301029995663981"),
            ("exp 0", "1"),
            ("exp(-40)", "4.2483542552916e-18"),
            ("abs(-3.5)", "3.5"),
            ("floor(-1.5)", "-2"),
            ("ceil(-1.5)", "-1"),
            ("ceil(1.2)", "2"),
            ("round(2.5)", "3"),
            ("1e3+1", "1001"),
            ("1.5e-3", "0.0015"),
            ("2e", "5.43656365691809"),
            ("2π", "6.28318530717959"),
            ("12345678901234567890+1", "12345678901234567891"),
            ("99999999*99999999", "9999999800000001"),
            ("1000000.01-1000000", "0.01"),
            ("4.35*100", "435"),
            ("1.1*1.1", "1.21"),
            ("(1+2", "3"),
        ] {
            assert_eq!(e(s), want, "{s}");
        }
        for (s, want) in [
            ("1/0", Wrong::Zero),
            ("5 mod 0", Wrong::Zero),
            ("√(-1)", Wrong::Undefined),
            ("(-8)^0.5", Wrong::Undefined),
            ("ln 0", Wrong::Undefined),
            ("tan 90", Wrong::Undefined),
            ("171!", Wrong::TooLarge),
            ("10^400", Wrong::TooLarge),
            ("2+", Wrong::Unfinished),
            ("", Wrong::Unfinished),
            ("foo 3", Wrong::Unfinished),
        ] {
            assert_eq!(eval(s, Angle::Degrees, Num::ZERO).unwrap_err(), want, "{s}");
        }
    }

    /// Whatever is pasted: no more than an error.
    #[test]
    fn nonsense_does_no_harm() {
        let many = 200_000;
        for one in [
            "-", "+", "(", "√", "sin ", "2^", "~", "not ", "!", "((", "1+(", "-(",
        ] {
            let s = format!("{}1", one.repeat(many));
            let _ = eval(&s, Angle::Degrees, Num::ZERO);
            let _ = bits(&s, 16, 64, 0);
            let _ = function(&s);
        }
        let mut x = 0x9E37_79B9u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        let words = [
            "1",
            "0",
            "9",
            ".",
            "e",
            "E",
            "+",
            "-",
            "−",
            "×",
            "/",
            "^",
            "(",
            ")",
            "%",
            "!",
            "√",
            "∛",
            "²",
            "³",
            "°",
            "π",
            "sin",
            "ln ",
            "abs",
            "mod",
            "ans",
            "x",
            "and",
            "or",
            "<<",
            ">>",
            "not",
            "a",
            "f",
            " ",
            "999999999999",
            "1e308",
            "1e-300",
            "é",
            "😀",
            ",",
            "_",
        ];
        for _ in 0..40_000 {
            let s: String = (0..next(14)).map(|_| words[next(words.len())]).collect();
            if let Ok((v, _)) = eval(&s, Angle::Radians, Num::Real(2.5)) {
                let _ = crate::number::grouped(&v.show(16));
            }
            let base = [2, 8, 10, 16][next(4)];
            let _ = bits(&s, base, [8, 16, 32, 64][next(4)], i64::MIN);
            if let Some(f) = function(&s) {
                let mut f = f.sampler();
                let _ = (f(0.0), f(-1e300), f(f64::NAN));
            }
        }
    }

    fn e(s: &str) -> String {
        match eval(s, Angle::Degrees, Num::int(42)) {
            Ok((v, _)) => v.show(16),
            Err(w) => format!("{w:?}"),
        }
    }

    #[test]
    fn sums() {
        for (s, want) in [
            ("2+3×4", "14"),
            ("(2+3)×4", "20"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("2^-1", "0.5"),
            ("10−−2", "12"),
            ("0,1+0,2", "0.3"),
            ("50+10%", "55"),
            ("50−10%", "45"),
            ("200×10%", "20"),
            ("10%", "0.1"),
            ("5!", "120"),
            ("3²+4²", "25"),
            ("√(3²+4²", "5"),
            ("√9×2", "6"),
            ("2√16", "8"),
            ("∛27", "3"),
            ("2(3+4)", "14"),
            ("17 mod 5", "2"),
            ("ans+1", "43"),
            ("1÷3×3", "1"),
            ("1.5e3", "1500"),
            ("1÷0", "Zero"),
            ("√(0−1)", "Undefined"),
            ("2+", "Unfinished"),
            ("2 3", "6"),
            (")", "Unfinished"),
            ("abc", "Unfinished"),
            ("171!", "TooLarge"),
            ("0^0", "1"),
            ("1 234×2", "2468"),
        ] {
            let s = s.replace("1 234", "1\u{202F}234");
            assert_eq!(e(&s), want, "{s}");
        }
    }

    #[test]
    fn functions_of_x() {
        let at = |s: &str, x: f64| function(s).map(|f| f.sampler()(x));
        assert_eq!(at("2x² − 1", 3.0), Some(17.0));
        assert_eq!(at("-x^2", 2.0), Some(-4.0));
        assert!((at("sin x", std::f64::consts::FRAC_PI_2).unwrap() - 1.0).abs() < 1e-12);
        assert!(at("1/x", 0.0).unwrap().is_nan());
        assert!(at("ln(x)", -1.0).unwrap().is_nan());
        assert_eq!(at("5", 1.0), Some(5.0));
        for bad in ["", "2 +", "foo(x)", "x y", "("] {
            assert!(at(bad, 1.0).is_none(), "{bad}");
        }
        // There is no x in a sum.
        assert!(eval("x", Angle::Degrees, Num::ZERO).is_err());
    }

    #[test]
    fn functions() {
        for (s, want) in [
            ("sin 30", "0.5"),
            ("sin(30)+1", "1.5"),
            ("cos 60", "0.5"),
            ("cos 90", "0"),
            ("tan 45", "1"),
            ("tan 90", "Undefined"),
            ("asin 1", "90"),
            ("log 1000", "3"),
            ("ln e", "1"),
            ("ln(e^2)", "2"),
            ("abs(−5)", "5"),
            ("2π", "6.28318530717959"),
            ("asin 2", "Undefined"),
        ] {
            assert_eq!(e(s), want, "{s}");
        }
        let (v, _) = eval("sin(π÷2)", Angle::Radians, Num::ZERO).unwrap();
        assert_eq!(v.show(16), "1");
        let (v, _) = eval("sin 180°", Angle::Radians, Num::ZERO).unwrap();
        assert_eq!(v.show(16), "0");
    }

    #[test]
    fn programmers() {
        let b = |s, base, n| bits(s, base, n, 7).map(|r| r.0);
        assert_eq!(b("ff and f0", 16, 64), Ok(0xf0));
        assert_eq!(b("1010 xor 110", 2, 64), Ok(0b1100));
        assert_eq!(b("1<<4|1", 10, 64), Ok(17));
        assert_eq!(b("not 0", 10, 64), Ok(-1));
        assert_eq!(b("127+1", 10, 8), Ok(-128));
        assert_eq!(b("ff", 16, 8), Ok(-1));
        assert_eq!(b("ffffffffffffffff", 16, 64), Ok(-1));
        assert_eq!(b("fffffffffffffffff", 16, 64), Err(Wrong::TooLarge));
        assert_eq!(b("7÷0", 10, 64), Err(Wrong::Zero));
        assert_eq!(b("ans×(2+3", 10, 64), Ok(35));
        assert_eq!(b("9", 8, 64), Err(Wrong::Unfinished));
        assert_eq!(b("1<<99", 10, 32), Ok(0));
        assert_eq!(in_base(-1, 16, 8), "FF");
        assert_eq!(in_base(-1, 10, 8), "-1");
        assert_eq!(in_base(5, 2, 64), "101");
        assert_eq!(wrap(0x1_0000_0001, 32), 1);
    }
}
