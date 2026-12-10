//! A small calculator for the launcher: `+ - * / % ^`, parentheses, decimals (with "." or
//! ","), unary minus, and "x" or "×" for multiplying. Pure; unit tested.
//!
//! Only input that looks like a sum is evaluated (at least one operator between numbers), so
//! typing an app name or a plain number never shows a result.

/// The value of `input` when it is an arithmetic expression with at least one operator.
pub fn eval(input: &str) -> Option<f64> {
    let s: Vec<char> = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            'x' | 'X' | '×' | '·' => '*',
            '÷' => '/',
            ',' => '.',
            c => c,
        })
        .collect();
    if s.is_empty()
        || !s
            .iter()
            .all(|c| c.is_ascii_digit() || "+-*/%^().".contains(*c))
    {
        return None;
    }
    // A sum needs an operator after a digit or ")" (so "-5" or "3" alone are not sums).
    let has_op = s
        .windows(2)
        .any(|w| (w[0].is_ascii_digit() || w[0] == ')' || w[0] == '.') && "+-*/%^".contains(w[1]));
    if !has_op {
        return None;
    }
    let mut p = Parser {
        s: &s,
        i: 0,
        depth: 0,
    };
    let v = p.expr()?;
    (p.i == s.len() && v.is_finite()).then_some(v)
}

/// The result as people write it: up to 10 significant decimals, no trailing zeros.
pub fn format(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    // Hundreds of digits, or nothing but zeros.
    if v.abs() >= 1e21 || v.abs() < 1e-9 {
        return format!("{v:e}");
    }
    let s = format!("{v:.10}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    // expr := term (('+' | '-') term)*
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c @ ('+' | '-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if c == '+' { v + r } else { v - r };
        }
        Some(v)
    }

    // term := unary (('*' | '/' | '%') unary)*
    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        while let Some(c @ ('*' | '/' | '%')) = self.peek() {
            self.i += 1;
            let r = self.unary()?;
            v = match c {
                '*' => v * r,
                '/' => v / r,
                _ => v % r,
            };
        }
        Some(v)
    }

    // power := atom ('^' unary)?   (right-associative)
    fn power(&mut self) -> Option<f64> {
        let base = self.atom()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let exp = self.unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    // unary := '-' unary | power   (so -2^2 is -4, as in Calculator)
    fn unary(&mut self) -> Option<f64> {
        // Whatever goes deeper comes through here. Pasted signs or brackets by the thousand
        // are no sum, and would take more stack than the dock has.
        self.depth += 1;
        if self.depth > 100 {
            return None;
        }
        let v = self.signed();
        self.depth -= 1;
        v
    }

    fn signed(&mut self) -> Option<f64> {
        if self.peek() == Some('-') {
            self.i += 1;
            return Some(-self.unary()?);
        }
        if self.peek() == Some('+') {
            self.i += 1;
            return self.unary();
        }
        self.power()
    }

    // atom := number | '(' expr ')'
    fn atom(&mut self) -> Option<f64> {
        if self.peek() == Some('(') {
            self.i += 1;
            let v = self.expr()?;
            if self.peek() != Some(')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        let text: String = self.s[start..self.i].iter().collect();
        text.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{eval, format};

    #[test]
    fn arithmetic() {
        assert_eq!(eval("12*7+3"), Some(87.0));
        assert_eq!(eval("(2^10)/4"), Some(256.0));
        assert_eq!(eval("2^3^2"), Some(512.0));
        assert_eq!(eval("-2^2"), Some(-4.0));
        assert_eq!(eval("2^-2*8"), Some(2.0));
        assert_eq!(eval("10 - -2"), Some(12.0));
        assert_eq!(eval("7 % 3"), Some(1.0));
        assert_eq!(eval("3 x 4"), Some(12.0));
        assert_eq!(eval("1,5+1"), Some(2.5));
        assert_eq!(eval("-(3+2)*2"), Some(-10.0));
    }

    #[test]
    fn not_sums() {
        for s in [
            "",
            "42",
            "-5",
            "chrome",
            "1+",
            "(1+2",
            "1++",
            "2/0",
            "notepad 2",
        ] {
            assert_eq!(eval(s), None, "{s}");
        }
    }

    /// Whatever is pasted into the launcher: the dock goes on.
    #[test]
    fn pasted_nonsense_does_no_harm() {
        for sign in ["(", "-", "+", "2^", "(-", "-(", "1*(", "2^-"] {
            let s = format!("1+{}", sign.repeat(100_000));
            assert_eq!(eval(&s), None, "{sign}");
            assert_eq!(eval(&(s + "1")), None, "{sign}");
        }
        assert_eq!(eval("1+-+-(-(+2))"), Some(-1.0));
        assert_eq!(eval(&format!("1{}", "+1".repeat(10_000))), Some(10_001.0));
        assert_eq!(eval(&format!("0{}", "+(-1)".repeat(1000))), Some(-1000.0));
    }

    #[test]
    fn results_read_well() {
        assert_eq!(format(87.0), "87");
        assert_eq!(format(1.0 / 3.0), "0.3333333333");
        assert_eq!(format(2.5), "2.5");
        assert_eq!(format(-10.0), "-10");
        assert_eq!(format(2f64.powi(64)), "18446744073709551616");
        assert_eq!(format(1e300), "1e300");
        assert_eq!(format(-1.5e-12), "-1.5e-12");
    }
}
