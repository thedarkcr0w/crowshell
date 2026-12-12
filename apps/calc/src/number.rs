//! Numbers as people mean them: 0.1 + 0.2 is 0.3 and a third times three is one. A number is
//! a fraction of whole numbers as long as that fits (38 digits), and a floating-point number
//! once it does not, or once something like a root came into it.

#[derive(Clone, Copy, Debug)]
pub enum Num {
    /// Reduced; what it is divided by is above zero.
    Exact(i128, i128),
    Real(f64),
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Num {
    pub const ZERO: Num = Num::Exact(0, 1);

    pub fn int(v: i128) -> Self {
        Num::Exact(v, 1)
    }

    /// `n / d`, as a fraction if it can be one.
    fn fraction(n: i128, d: i128) -> Option<Self> {
        if d == 0 || n == i128::MIN || d == i128::MIN {
            return None;
        }
        let g = gcd(n.unsigned_abs(), d.unsigned_abs()).max(1) as i128;
        let s = if d < 0 { -1 } else { 1 };
        Some(Num::Exact(s * n / g, s * d / g))
    }

    pub fn real(v: f64) -> Self {
        // A whole number that is certain to be the one meant.
        if v.fract() == 0.0 && v.abs() < 9.0e15 {
            Num::Exact(v as i128, 1)
        } else {
            Num::Real(v)
        }
    }

    pub fn f64(self) -> f64 {
        match self {
            Num::Exact(n, d) => n as f64 / d as f64,
            Num::Real(v) => v,
        }
    }

    pub fn whole(self) -> Option<i128> {
        match self {
            Num::Exact(n, 1) => Some(n),
            _ => None,
        }
    }

    pub fn is_zero(self) -> bool {
        self.f64() == 0.0
    }

    /// Digits with at most one ".", and an exponent perhaps.
    pub fn parse(s: &str) -> Option<Self> {
        let (digits, exp) = match s.split_once(['e', 'E']) {
            Some((d, e)) => (d, e.parse::<i32>().ok()?),
            None => (s, 0),
        };
        let exact = || {
            let (a, b) = digits.split_once('.').unwrap_or((digits, ""));
            let n: i128 = format!("{a}{b}").parse().ok()?;
            let e = exp - b.len() as i32;
            let ten = 10i128.checked_pow(e.unsigned_abs())?;
            if e >= 0 {
                Some(Num::int(n.checked_mul(ten)?))
            } else {
                Self::fraction(n, ten)
            }
        };
        if digits.is_empty() || digits == "." {
            return None;
        }
        exact().or_else(|| {
            let v: f64 = s.parse().ok()?;
            v.is_finite().then_some(Num::Real(v))
        })
    }

    pub fn neg(self) -> Self {
        match self {
            Num::Exact(n, d) => Num::Exact(-n, d),
            Num::Real(v) => Num::Real(-v),
        }
    }

    pub fn add(self, o: Self) -> Self {
        if let (Num::Exact(a, b), Num::Exact(c, d)) = (self, o)
            && let Some(x) = (|| {
                let n = a.checked_mul(d)?.checked_add(c.checked_mul(b)?)?;
                Self::fraction(n, b.checked_mul(d)?)
            })()
        {
            return x;
        }
        Num::Real(self.f64() + o.f64())
    }

    pub fn sub(self, o: Self) -> Self {
        self.add(o.neg())
    }

    pub fn mul(self, o: Self) -> Self {
        if let (Num::Exact(a, b), Num::Exact(c, d)) = (self, o)
            && let Some(x) = (|| Self::fraction(a.checked_mul(c)?, b.checked_mul(d)?))()
        {
            return x;
        }
        Num::Real(self.f64() * o.f64())
    }

    pub fn div(self, o: Self) -> Option<Self> {
        if o.is_zero() {
            return None;
        }
        if let (Num::Exact(a, b), Num::Exact(c, d)) = (self, o)
            && let Some(x) = (|| Self::fraction(a.checked_mul(d)?, b.checked_mul(c)?))()
        {
            return Some(x);
        }
        Some(Num::Real(self.f64() / o.f64()))
    }

    /// What is left after dividing, with the sign of what it is divided by.
    pub fn modulo(self, o: Self) -> Option<Self> {
        if o.is_zero() {
            return None;
        }
        if let (Some(a), Some(b)) = (self.whole(), o.whole()) {
            let r = a % b;
            return Some(Num::int(if r != 0 && (r < 0) != (b < 0) {
                r + b
            } else {
                r
            }));
        }
        // 0.3 mod 0.1 is nothing.
        if let Some(Num::Exact(n, d)) = self.div(o) {
            let r = self.sub(o.mul(Num::int(n.div_euclid(d))));
            if matches!(r, Num::Exact(..)) {
                return Some(r);
            }
        }
        let (a, b) = (self.f64(), o.f64());
        Some(Num::real(a - b * (a / b).floor()))
    }

    pub fn pow(self, o: Self) -> Option<Self> {
        if let (Num::Exact(n, d), Some(e)) = (self, o.whole())
            && e.unsigned_abs() <= 1000
        {
            let p = e.unsigned_abs() as u32;
            if e < 0 && n == 0 {
                return None;
            }
            if let (Some(n), Some(d)) = (n.checked_pow(p), d.checked_pow(p)) {
                let x = if e < 0 {
                    Self::fraction(d, n)
                } else {
                    Self::fraction(n, d)
                };
                if x.is_some() {
                    return x;
                }
            }
        }
        let v = self.f64().powf(o.f64());
        v.is_finite().then_some(Num::real(v))
    }

    /// The whole number below (`half`: the nearest one, away from zero in the middle).
    pub fn floor(self, half: bool) -> Self {
        match self {
            Num::Exact(n, d) if half => {
                let away = |n: i128| n.checked_mul(2)?.checked_add(d)?.checked_div(2 * d);
                let r = away(n.abs()).filter(|_| d < i128::MAX / 2);
                r.map_or(Num::real(self.f64().round()), |r| Num::int(r * n.signum()))
            }
            Num::Exact(n, d) => Num::int(n.div_euclid(d)),
            Num::Real(v) => Num::real(if half { v.round() } else { v.floor() }),
        }
    }

    /// The square root, exact when it is.
    pub fn sqrt(self) -> Option<Self> {
        if let Num::Exact(n, d) = self
            && n >= 0
        {
            let (a, b) = (n.isqrt(), d.isqrt());
            if a * a == n && b * b == d {
                return Some(Num::Exact(a, b));
            }
        }
        let v = self.f64();
        (v >= 0.0).then(|| Num::real(v.sqrt()))
    }

    /// As it is written: whole numbers in full, others with up to `digits` digits, very
    /// large and very small ones with an exponent.
    pub fn show(self, digits: usize) -> String {
        let v = self.f64();
        if let Some(n) = self.whole()
            && (n.unsigned_abs() < 10u128.pow(20))
        {
            return n.to_string();
        }
        if v == 0.0 {
            return "0".into();
        }
        let size = v.abs().log10().floor() as i32;
        if !(-7..20).contains(&size) {
            let s = format!("{v:.*e}", digits.min(14) - 1);
            let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
            let m = if m.contains('.') {
                m.trim_end_matches('0').trim_end_matches('.')
            } else {
                m
            };
            let sign = if e.starts_with('-') { "" } else { "+" };
            return format!("{m}e{sign}{e}");
        }
        // A floating-point number is good for fifteen digits.
        let most = if matches!(self, Num::Real(_)) {
            15
        } else {
            digits
        };
        let after = (most.min(digits) as i32 - 1 - size).clamp(0, 30) as usize;
        let s = match self {
            Num::Exact(n, d) => long_division(n, d, after).unwrap_or(format!("{v:.after$}")),
            Num::Real(_) => format!("{v:.after$}"),
        };
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    }

    /// As it is kept in a file, to come back exactly: "1/3", or "r:" and a floating-point
    /// number.
    pub fn kept(self) -> String {
        match self {
            Num::Exact(n, d) => format!("{n}/{d}"),
            Num::Real(v) => format!("r:{v:e}"),
        }
    }

    /// What [`Num::kept`] wrote; nothing of what is not.
    pub fn from_kept(s: &str) -> Option<Self> {
        if let Some(v) = s.strip_prefix("r:") {
            let v: f64 = v.trim().parse().ok()?;
            return v.is_finite().then_some(Num::Real(v));
        }
        let (n, d) = s.split_once('/')?;
        let (n, d): (i128, i128) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
        Self::fraction(n, d)
    }
}

/// `n / d` with so many digits after the point, rounded.
fn long_division(n: i128, d: i128, after: usize) -> Option<String> {
    let sign = if n < 0 { "-" } else { "" };
    let (n, d) = (n.unsigned_abs(), d.unsigned_abs());
    let (mut whole, mut rest) = (n / d, n % d);
    let mut digits = Vec::with_capacity(after);
    for _ in 0..after {
        rest = rest.checked_mul(10)?;
        digits.push((rest / d) as u8);
        rest %= d;
    }
    if rest.checked_mul(2)? >= d {
        let mut i = digits.len();
        loop {
            if i == 0 {
                whole += 1;
                break;
            }
            i -= 1;
            if digits[i] < 9 {
                digits[i] += 1;
                break;
            }
            digits[i] = 0;
        }
    }
    let tail: String = digits.iter().map(|d| (b'0' + d) as char).collect();
    Some(if after == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{tail}")
    })
}

/// A narrow space between every three digits of the whole part.
pub fn grouped(s: &str) -> String {
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s),
    };
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let mut out = String::from(sign);
    for (i, c) in s[..end].chars().enumerate() {
        if i > 0 && (end - i).is_multiple_of(3) {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out.push_str(&s[end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Num {
        Num::parse(s).unwrap()
    }

    #[test]
    fn as_people_mean_them() {
        assert_eq!(n("0.1").add(n("0.2")).show(20), "0.3");
        let third = n("1").div(n("3")).unwrap();
        assert_eq!(third.mul(n("3")).show(20), "1");
        assert_eq!(third.show(16), "0.3333333333333333");
        assert_eq!(n("2").div(n("3")).unwrap().show(5), "0.66667");
        assert_eq!(n("1.5e3").show(16), "1500");
        assert_eq!(
            n("99999999999").mul(n("99999999999")).show(16),
            "9.9999999998e+21"
        );
        assert_eq!(n("2").pow(n("0.5")).unwrap().show(16), "1.4142135623731");
        assert_eq!(n("4").sqrt().unwrap().show(16), "2");
        assert_eq!(n("2.25").sqrt().unwrap().show(16), "1.5");
        assert_eq!(n("2").pow(n("-2")).unwrap().show(16), "0.25");
        assert_eq!(n("1e-9").show(16), "1e-9");
        assert_eq!(n("7").modulo(n("-3")).unwrap().show(16), "-2");
        assert_eq!(n("0.3").modulo(n("0.1")).unwrap().show(16), "0");
        assert_eq!(n("-5.5").modulo(n("2")).unwrap().show(16), "0.5");
        assert_eq!(n("5.5").modulo(n("-2")).unwrap().show(16), "-0.5");
        for (a, down, near) in [
            ("2.5", "2", "3"),
            ("-2.5", "-3", "-3"),
            ("-0.4", "-1", "0"),
            ("7", "7", "7"),
            (
                "12345678901234567890.5",
                "12345678901234567890",
                "12345678901234567891",
            ),
        ] {
            assert_eq!(n(a).floor(false).show(30), down, "{a}");
            assert_eq!(n(a).floor(true).show(30), near, "{a}");
        }
        assert!(n("1").div(n("0")).is_none());
        assert!(n("0").pow(n("-1")).is_none());
        assert!(n("-1").sqrt().is_none());
        assert_eq!(n("0.999999").show(3), "1");
        assert_eq!(n("-0.5").show(16), "-0.5");
    }

    #[test]
    fn grouping() {
        let g = |s| grouped(s).replace('\u{202F}', "_");
        assert_eq!(g("1234567.8901"), "1_234_567.8901");
        assert_eq!(g("-123"), "-123");
        assert_eq!(g("-1234"), "-1_234");
        assert_eq!(g("1e+21"), "1e+21");
    }

    #[test]
    fn kept_and_back() {
        let third = n("1").div(n("3")).unwrap();
        let root = n("2").sqrt().unwrap();
        for v in [third, root, n("-12.5"), Num::ZERO, n("1e300")] {
            let back = Num::from_kept(&v.kept()).unwrap();
            assert_eq!(back.kept(), v.kept());
        }
        assert_eq!(third.kept(), "1/3");
        // A third times three is one again, as before it was kept.
        let back = Num::from_kept("1/3").unwrap();
        assert_eq!(back.mul(n("3")).show(20), "1");
        assert_eq!(Num::from_kept("2/4").unwrap().kept(), "1/2");
        for bad in ["", "1/0", "x/2", "r:inf", "r:NaN", "r:", "3"] {
            assert!(Num::from_kept(bad).is_none(), "{bad}");
        }
    }
}
