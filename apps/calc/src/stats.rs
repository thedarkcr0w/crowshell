//! Windows 7's Statistics: numbers added one after the other, and what can be said of them.
//! Worked out with [`Num`], so the mean of 0.1, 0.2 and 0.3 is 0.2 and not almost.

use crate::number::Num;

/// What Windows 7 showed (n, Σx, x̄, Σx², x̄², σn, σn−1), and the median, the lowest and the
/// highest.
pub struct Summary {
    pub count: usize,
    pub sum: Num,
    pub mean: Num,
    pub median: Num,
    pub sum_of_squares: Num,
    pub mean_of_squares: Num,
    /// Of all there is (σn), and of a sample (σn−1, none for one number).
    pub deviation: Option<Num>,
    pub sample_deviation: Option<Num>,
    pub lowest: Num,
    pub highest: Num,
}

/// Nothing for no numbers.
pub fn summary(all: &[Num]) -> Option<Summary> {
    let n = Num::int(all.len() as i128);
    let sum = all.iter().fold(Num::ZERO, |s, v| s.add(*v));
    let sum_of_squares = all.iter().fold(Num::ZERO, |s, v| s.add(v.mul(*v)));
    let mean = sum.div(n)?;
    // From the mean, which loses less than Σx² − n·x̄² does when the numbers are large.
    let spread = all.iter().fold(Num::ZERO, |s, v| {
        let d = v.sub(mean);
        s.add(d.mul(d))
    });
    let root = |v: Option<Num>| {
        let v = v?;
        // Rounding may leave a little below nothing.
        if v.f64() < 0.0 {
            Some(Num::ZERO)
        } else {
            v.sqrt()
        }
    };
    let mut sorted = all.to_vec();
    sorted.sort_by(|a, b| a.f64().total_cmp(&b.f64()));
    let half = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[half]
    } else {
        sorted[half - 1].add(sorted[half]).div(Num::int(2))?
    };
    Some(Summary {
        count: all.len(),
        sum,
        mean,
        median,
        sum_of_squares,
        mean_of_squares: sum_of_squares.div(n)?,
        deviation: root(spread.div(n)),
        sample_deviation: root(spread.div(Num::int(all.len() as i128 - 1))),
        lowest: sorted[0],
        highest: sorted[sorted.len() - 1],
    })
}

impl Summary {
    /// What the page calls them.
    pub const NAMES: [&'static str; 10] = [
        "Count  n",
        "Sum  Σx",
        "Mean  x̄",
        "Median",
        "Sum of squares  Σx²",
        "Mean of squares  x̄²",
        "Deviation  σn",
        "Sample  σn−1",
        "Lowest",
        "Highest",
    ];

    /// Each with its name, as the page shows them.
    pub fn lines(&self) -> [(&'static str, Option<Num>); 10] {
        let v = [
            Some(Num::int(self.count as i128)),
            Some(self.sum),
            Some(self.mean),
            Some(self.median),
            Some(self.sum_of_squares),
            Some(self.mean_of_squares),
            self.deviation,
            self.sample_deviation,
            Some(self.lowest),
            Some(self.highest),
        ];
        std::array::from_fn(|i| (Self::NAMES[i], v[i]))
    }
}

/// Numbers that were pasted or typed one after the other: "1 2.5 −3", a column from a table,
/// "1,5; 2,5" with commas for points. What is no number is given back.
pub fn numbers(text: &str) -> (Vec<String>, Vec<String>) {
    let text = text.replace(['\u{202F}', '\u{A0}'], "");
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for piece in text
        .split(|c: char| c.is_whitespace() || c == ';')
        .map(|p| p.trim_end_matches(','))
        .filter(|p| !p.is_empty())
    {
        let commas = piece.matches(',').count();
        let piece = match (commas, piece.contains('.')) {
            (0, _) => piece.to_string(),
            // One comma alone is a decimal point; more, or with a point, group thousands.
            (1, false) => piece.replace(',', "."),
            _ => piece.replace(',', ""),
        };
        if piece.chars().any(|c| c.is_ascii_digit()) {
            good.push(piece);
        } else {
            bad.push(piece);
        }
    }
    (good, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Num {
        Num::parse(s).unwrap()
    }

    fn show(v: Option<Num>) -> String {
        v.map_or("-".into(), |v| v.show(10))
    }

    #[test]
    fn as_windows_7_said() {
        let all = ["2", "4", "4", "4", "5", "5", "7", "9"].map(n);
        let s = summary(&all).unwrap();
        assert_eq!(s.count, 8);
        assert_eq!(s.sum.show(10), "40");
        assert_eq!(s.mean.show(10), "5");
        assert_eq!(s.median.show(10), "4.5");
        assert_eq!(s.sum_of_squares.show(10), "232");
        assert_eq!(s.mean_of_squares.show(10), "29");
        assert_eq!(show(s.deviation), "2");
        assert_eq!(show(s.sample_deviation), "2.138089935");
        assert_eq!(
            (s.lowest.show(10), s.highest.show(10)),
            ("2".into(), "9".into())
        );
        // Exactly, as people mean them.
        let s = summary(&["0.1", "0.2", "0.3"].map(n)).unwrap();
        assert_eq!(s.mean.show(16), "0.2");
        assert_eq!(s.median.show(16), "0.2");
        // One number: no sample to speak of.
        let s = summary(&[n("-3")]).unwrap();
        assert_eq!(
            (show(s.deviation), show(s.sample_deviation)),
            ("0".into(), "-".into())
        );
        assert!(summary(&[]).is_none());
        // Large ones, far from nothing, still spread a little.
        let s = summary(&["1e15", "1e15", "1.000000000000002e15"].map(n)).unwrap();
        assert!(s.deviation.unwrap().f64() > 0.0);
        assert_eq!(s.lines()[0].1.unwrap().show(10), "3");
    }

    #[test]
    fn pasted() {
        let (good, bad) = numbers("1 2,5; −3\t4,000.5  x 1\u{202F}234 7,");
        assert_eq!(good, ["1", "2.5", "−3", "4000.5", "1234", "7"]);
        assert_eq!(bad, ["x"]);
        assert_eq!(numbers("1,234,567").0, ["1234567"]);
        assert_eq!(numbers("").0, Vec::<String>::new());
    }
}
