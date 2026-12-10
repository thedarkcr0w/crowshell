//! Days between dates, and dates so long after others. The calendar as it is used today,
//! also for years before it was.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

pub fn days_in(y: i32, m: u32) -> u32 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

impl Date {
    /// The same day of a month, or its last if it has no such day.
    pub fn clamped(y: i32, m: u32, d: u32) -> Self {
        let (y, m) = (y.clamp(1, 9999), m.clamp(1, 12));
        Self {
            y,
            m,
            d: d.clamp(1, days_in(y, m)),
        }
    }

    /// Days since 1 March of the year 0 (years begin in March, so that the leap day is last).
    pub fn number(self) -> i64 {
        let y = i64::from(self.y) - i64::from(self.m < 3);
        let m = i64::from((self.m + 9) % 12);
        365 * y + y.div_euclid(4) - y.div_euclid(100)
            + y.div_euclid(400)
            + (153 * m + 2) / 5
            + i64::from(self.d)
            - 1
    }

    pub fn from_number(n: i64) -> Self {
        let era = n.div_euclid(146_097);
        let day = n.rem_euclid(146_097);
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let doy = day - (365 * year + year / 4 - year / 100);
        let m = (5 * doy + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        Self {
            y: (year + era * 400 + i64::from(month < 3)) as i32,
            m: month as u32,
            d: (doy - (153 * m + 2) / 5 + 1) as u32,
        }
    }

    pub fn weekday(self) -> &'static str {
        // 1 March 0 was a Wednesday.
        WEEKDAYS[(self.number() + 2).rem_euclid(7) as usize]
    }

    /// ISO 8601: week 1 is the one with the year's first Thursday.
    pub fn week(self) -> u32 {
        let n = self.number();
        let weekday = (n + 2).rem_euclid(7);
        let thursday = Self::from_number(n - weekday + 3);
        let first = Self {
            m: 1,
            d: 1,
            ..thursday
        };
        ((thursday.number() - first.number()) / 7 + 1) as u32
    }

    /// Years, then months, then days later (or earlier).
    pub fn plus(self, years: i32, months: i32, days: i64) -> Self {
        let m = self.y * 12 + self.m as i32 - 1 + years * 12 + months;
        let d = Self::clamped(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, self.d);
        let (low, high) = (Self::clamped(1, 1, 1), Self::clamped(9999, 12, 31));
        Self::from_number((d.number() + days).clamp(low.number(), high.number()))
    }

    pub fn long(self) -> String {
        let t = crow_win32::clock::date(self.y as u16, self.m as u16, self.d as u16);
        match t.date_words("MMMM d, yyyy") {
            // Windows' calendar starts later than ours.
            date if date.is_empty() => {
                let month = MONTHS[self.m as usize - 1];
                format!("{}, {month} {}, {}", self.weekday(), self.d, self.y)
            }
            date => format!("{}, {}", self.weekday(), String::from_utf16_lossy(&date)),
        }
    }
}

/// Whole years, months and days from one date to a later one, and all the days.
pub fn between(a: Date, b: Date) -> (i32, i32, i64, i64) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let mut months = (b.y - a.y) * 12 + b.m as i32 - a.m as i32;
    if a.plus(0, months, 0) > b {
        months -= 1;
    }
    let rest = b.number() - a.plus(0, months, 0).number();
    (months / 12, months % 12, rest, b.number() - a.number())
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn d(y: i32, m: u32, d: u32) -> Date {
        Date { y, m, d }
    }

    #[test]
    fn numbers() {
        assert_eq!(d(2026, 12, 10).weekday(), "Thursday");
        assert_eq!(d(2000, 1, 1).weekday(), "Saturday");
        assert_eq!(d(1969, 7, 20).weekday(), "Sunday");
        let mut last = d(1899, 12, 31).number();
        for y in 1900..2101 {
            for m in 1..=12 {
                for day in 1..=days_in(y, m) {
                    let x = d(y, m, day);
                    assert_eq!(x.number(), last + 1);
                    assert_eq!(Date::from_number(x.number()), x);
                    last += 1;
                }
            }
        }
    }

    #[test]
    fn weeks() {
        assert_eq!(d(2026, 12, 10).week(), 50);
        assert_eq!(d(2021, 1, 1).week(), 53);
        assert_eq!(d(2024, 12, 30).week(), 1);
        assert_eq!(d(2026, 1, 1).week(), 1);
    }

    #[test]
    fn known_days() {
        for (date, weekday, week) in [
            (d(1, 1, 1), "Monday", 1),
            (d(1582, 10, 15), "Friday", 41),
            (d(1776, 7, 4), "Thursday", 27),
            (d(1900, 1, 1), "Monday", 1),
            (d(1945, 5, 8), "Tuesday", 19),
            (d(1970, 1, 1), "Thursday", 1),
            (d(1989, 11, 9), "Thursday", 45),
            (d(2000, 2, 29), "Tuesday", 9),
            (d(2016, 1, 3), "Sunday", 53),
            (d(2018, 12, 31), "Monday", 1),
            (d(2020, 12, 31), "Thursday", 53),
            (d(2027, 1, 1), "Friday", 53),
            (d(2100, 3, 1), "Monday", 9),
            (d(9999, 12, 31), "Friday", 52),
        ] {
            assert_eq!((date.weekday(), date.week()), (weekday, week), "{date:?}");
        }
        let days = |a: Date, b: Date| b.number() - a.number();
        assert_eq!(days(d(1970, 1, 1), d(2000, 1, 1)), 10_957);
        assert_eq!(days(d(1970, 1, 1), d(2038, 1, 19)), 24_855);
        assert_eq!(days(d(1900, 1, 1), d(1901, 1, 1)), 365);
        assert_eq!(days(d(2000, 1, 1), d(2001, 1, 1)), 366);
        assert_eq!(days(d(1, 1, 1), d(9999, 12, 31)), 3_652_058);
    }

    /// Over four hundred years: what is between two dates leads from one to the other, and it
    /// is what Windows says about weekdays.
    #[test]
    fn spans_lead_there() {
        let mut x = 0x2545_F491u32;
        let mut next = move |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x % n
        };
        for _ in 0..20_000 {
            let mut one = || {
                let (y, m) = (1800 + next(400) as i32, 1 + next(12));
                d(y, m, 1 + next(days_in(y, m)))
            };
            let (a, b) = (one(), one());
            let (a, b) = (a.min(b), a.max(b));
            let (years, months, rest, all) = between(a, b);
            assert!(years >= 0 && (0..12).contains(&months) && (0..31).contains(&rest));
            assert_eq!(a.plus(years, months, rest), b, "{a:?} {b:?}");
            assert_eq!(a.plus(0, 0, all), b);
            assert_eq!(b.plus(0, 0, -all), a);
            let w = crow_win32::clock::weekday(a.y as u16, a.m as u16, a.d as u16);
            assert_eq!(WEEKDAYS[(w as usize + 6) % 7], a.weekday());
        }
    }

    #[test]
    fn spans() {
        assert_eq!(between(d(2024, 2, 29), d(2025, 2, 28)), (1, 0, 0, 365));
        assert_eq!(between(d(2026, 1, 31), d(2026, 3, 1)), (0, 1, 1, 29));
        assert_eq!(between(d(2026, 12, 25), d(2026, 12, 10)), (0, 0, 15, 15));
        assert_eq!(d(2024, 1, 31).plus(0, 1, 0), d(2024, 2, 29));
        assert_eq!(d(2024, 3, 1).plus(0, 0, -1), d(2024, 2, 29));
        assert_eq!(d(2026, 12, 10).plus(-1, -12, 0), d(2024, 12, 10));
        assert_eq!(d(9999, 12, 31).plus(1, 0, 99), d(9999, 12, 31));
    }
}
