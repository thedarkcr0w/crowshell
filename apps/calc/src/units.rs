//! Units: how many of the first of its kind one is, and, for temperatures, what zero is.

pub struct Unit {
    pub name: &'static str,
    pub short: &'static str,
    factor: f64,
    offset: f64,
}

pub struct Kind {
    pub name: &'static str,
    pub glyph: char,
    pub units: &'static [Unit],
}

const fn u(name: &'static str, short: &'static str, factor: f64) -> Unit {
    Unit {
        name,
        short,
        factor,
        offset: 0.0,
    }
}

const fn t(name: &'static str, short: &'static str, factor: f64, offset: f64) -> Unit {
    Unit {
        name,
        short,
        factor,
        offset,
    }
}

pub const KINDS: [Kind; 12] = [
    Kind {
        name: "Length",
        glyph: '\u{ECC6}',
        units: &[
            u("Meters", "m", 1.0),
            u("Millimeters", "mm", 0.001),
            u("Centimeters", "cm", 0.01),
            u("Kilometers", "km", 1000.0),
            u("Inches", "in", 0.0254),
            u("Feet", "ft", 0.3048),
            u("Yards", "yd", 0.9144),
            u("Miles", "mi", 1609.344),
            u("Nautical miles", "nmi", 1852.0),
            u("Micrometers", "µm", 1e-6),
        ],
    },
    Kind {
        name: "Weight",
        glyph: '\u{E7B8}',
        units: &[
            u("Kilograms", "kg", 1.0),
            u("Grams", "g", 0.001),
            u("Milligrams", "mg", 1e-6),
            u("Tonnes", "t", 1000.0),
            u("Ounces", "oz", 0.028349523125),
            u("Pounds", "lb", 0.45359237),
            u("Stone", "st", 6.35029318),
            u("US tons", "ton", 907.18474),
            u("Carats", "ct", 0.0002),
        ],
    },
    Kind {
        name: "Temperature",
        glyph: '\u{E9CA}',
        units: &[
            t("Celsius", "°C", 1.0, 0.0),
            t("Fahrenheit", "°F", 5.0 / 9.0, -32.0),
            t("Kelvin", "K", 1.0, -273.15),
        ],
    },
    Kind {
        name: "Volume",
        glyph: '\u{EB42}',
        units: &[
            u("Liters", "l", 1.0),
            u("Milliliters", "ml", 0.001),
            u("Cubic meters", "m³", 1000.0),
            u("Teaspoons (US)", "tsp", 0.00492892159375),
            u("Tablespoons (US)", "tbsp", 0.01478676478125),
            u("Fluid ounces (US)", "fl oz", 0.0295735295625),
            u("Cups (US)", "cup", 0.2365882365),
            u("Pints (US)", "pt", 0.473176473),
            u("Gallons (US)", "gal", 3.785411784),
            u("Pints (UK)", "pt", 0.56826125),
            u("Gallons (UK)", "gal", 4.54609),
        ],
    },
    Kind {
        name: "Area",
        glyph: '\u{E739}',
        units: &[
            u("Square meters", "m²", 1.0),
            u("Square centimeters", "cm²", 1e-4),
            u("Hectares", "ha", 10_000.0),
            u("Square kilometers", "km²", 1e6),
            u("Square inches", "in²", 0.00064516),
            u("Square feet", "ft²", 0.09290304),
            u("Acres", "ac", 4046.8564224),
            u("Square miles", "mi²", 2589988.110336),
        ],
    },
    Kind {
        name: "Speed",
        glyph: '\u{EC4A}',
        units: &[
            u("Kilometers per hour", "km/h", 1.0 / 3.6),
            u("Miles per hour", "mph", 0.44704),
            u("Meters per second", "m/s", 1.0),
            u("Knots", "kn", 1852.0 / 3600.0),
            u("Feet per second", "ft/s", 0.3048),
            u("Mach (at sea level)", "Ma", 340.3),
        ],
    },
    Kind {
        name: "Time",
        glyph: '\u{E823}',
        units: &[
            u("Seconds", "s", 1.0),
            u("Milliseconds", "ms", 0.001),
            u("Microseconds", "µs", 1e-6),
            u("Minutes", "min", 60.0),
            u("Hours", "h", 3600.0),
            u("Days", "d", 86_400.0),
            u("Weeks", "wk", 604_800.0),
            u("Years", "yr", 31_557_600.0),
        ],
    },
    Kind {
        name: "Data",
        glyph: '\u{EDA2}',
        units: &[
            u("Megabytes", "MB", 1e6),
            u("Bytes", "B", 1.0),
            u("Kilobytes", "kB", 1e3),
            u("Gigabytes", "GB", 1e9),
            u("Terabytes", "TB", 1e12),
            u("Kibibytes", "KiB", 1024.0),
            u("Mebibytes", "MiB", 1048576.0),
            u("Gibibytes", "GiB", 1073741824.0),
            u("Tebibytes", "TiB", 1099511627776.0),
            u("Bits", "b", 0.125),
            u("Megabits", "Mb", 125_000.0),
            u("Gigabits", "Gb", 1.25e8),
        ],
    },
    Kind {
        name: "Energy",
        glyph: '\u{E945}',
        units: &[
            u("Joules", "J", 1.0),
            u("Kilojoules", "kJ", 1000.0),
            u("Calories", "cal", 4.184),
            u("Kilocalories", "kcal", 4184.0),
            u("Watt-hours", "Wh", 3600.0),
            u("Kilowatt-hours", "kWh", 3.6e6),
            u("BTU", "BTU", 1055.05585262),
            u("Electronvolts", "eV", 1.602176634e-19),
        ],
    },
    Kind {
        name: "Power",
        glyph: '\u{E7E8}',
        units: &[
            u("Watts", "W", 1.0),
            u("Kilowatts", "kW", 1000.0),
            u("Horsepower (metric)", "PS", 735.49875),
            u("Horsepower (US)", "hp", 745.6998715822702),
            u("BTU per minute", "BTU/min", 17.584264210333),
        ],
    },
    Kind {
        name: "Pressure",
        glyph: '\u{EC48}',
        units: &[
            u("Bar", "bar", 100_000.0),
            u("Pascals", "Pa", 1.0),
            u("Kilopascals", "kPa", 1000.0),
            u("Atmospheres", "atm", 101_325.0),
            u("PSI", "psi", 6894.757293168),
            u("Millimeters of mercury", "mmHg", 133.322387415),
        ],
    },
    Kind {
        name: "Angle",
        glyph: '\u{E7AD}',
        units: &[
            u("Degrees", "°", 1.0),
            u("Radians", "rad", 180.0 / std::f64::consts::PI),
            u("Gradians", "gon", 0.9),
            u("Turns", "tr", 360.0),
            u("Arcminutes", "′", 1.0 / 60.0),
            u("Arcseconds", "″", 1.0 / 3600.0),
        ],
    },
];

pub fn convert(v: f64, from: &Unit, to: &Unit) -> f64 {
    let to_zero = (v + from.offset) * from.factor / to.factor;
    let r = to_zero - to.offset;
    // Where a scale begins elsewhere, what is left of its zero by rounding is none of it.
    if r.abs() < to.offset.abs() * 1e-14 {
        0.0
    } else {
        r
    }
}

/// A converted number: as many digits as mean something.
pub fn show(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    // Twelve digits, to leave out what the conversion itself got wrong.
    let size = v.abs().log10().floor() as i32;
    let r = if (-6..15).contains(&size) {
        let s = format!("{v:.*}", (11 - size).clamp(0, 18) as usize);
        s.parse().unwrap_or(v)
    } else {
        v
    };
    crate::number::Num::real(r).show(12)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(kind: &str, v: f64, from: &str, to: &str) -> String {
        let k = KINDS.iter().find(|k| k.name == kind).unwrap();
        let f = |n: &str| k.units.iter().find(|u| u.name == n).unwrap();
        show(convert(v, f(from), f(to)))
    }

    #[test]
    fn converts() {
        assert_eq!(c("Temperature", 100.0, "Celsius", "Fahrenheit"), "212");
        assert_eq!(c("Temperature", -40.0, "Fahrenheit", "Celsius"), "-40");
        assert_eq!(c("Temperature", 0.0, "Celsius", "Kelvin"), "273.15");
        assert_eq!(c("Length", 1.0, "Miles", "Kilometers"), "1.609344");
        assert_eq!(c("Length", 5.0, "Feet", "Centimeters"), "152.4");
        assert_eq!(c("Data", 1.0, "Terabytes", "Tebibytes"), "0.909494701773");
        assert_eq!(
            c("Speed", 100.0, "Kilometers per hour", "Miles per hour"),
            "62.1371192237"
        );
        assert_eq!(c("Angle", 180.0, "Degrees", "Radians"), "3.14159265359");
        for (kind, v, from, to, wants) in [
            ("Length", 1.0, "Inches", "Centimeters", "2.54"),
            ("Length", 1.0, "Miles", "Feet", "5280"),
            ("Length", 1.0, "Yards", "Meters", "0.9144"),
            ("Length", 1.0, "Nautical miles", "Meters", "1852"),
            ("Length", 1.0, "Meters", "Inches", "39.3700787402"),
            ("Length", 1.0, "Kilometers", "Miles", "0.621371192237"),
            ("Length", 1.0, "Millimeters", "Micrometers", "1000"),
            ("Weight", 1.0, "Pounds", "Ounces", "16"),
            ("Weight", 1.0, "Stone", "Pounds", "14"),
            ("Weight", 1.0, "US tons", "Pounds", "2000"),
            ("Weight", 1.0, "Kilograms", "Pounds", "2.20462262185"),
            ("Weight", 5.0, "Carats", "Grams", "1"),
            ("Weight", 1.0, "Tonnes", "Milligrams", "1000000000"),
            ("Temperature", 98.6, "Fahrenheit", "Celsius", "37"),
            (
                "Temperature",
                451.0,
                "Fahrenheit",
                "Celsius",
                "232.777777778",
            ),
            ("Temperature", 0.0, "Kelvin", "Fahrenheit", "-459.67"),
            ("Temperature", 0.0, "Kelvin", "Celsius", "-273.15"),
            ("Temperature", 32.0, "Fahrenheit", "Celsius", "0"),
            ("Temperature", -160.0 / 9.0, "Celsius", "Fahrenheit", "0"),
            ("Temperature", -273.15, "Celsius", "Kelvin", "0"),
            ("Temperature", -459.67, "Fahrenheit", "Kelvin", "0"),
            ("Volume", 1.0, "Gallons (US)", "Fluid ounces (US)", "128"),
            ("Volume", 1.0, "Gallons (US)", "Pints (US)", "8"),
            ("Volume", 1.0, "Cups (US)", "Tablespoons (US)", "16"),
            ("Volume", 1.0, "Tablespoons (US)", "Teaspoons (US)", "3"),
            ("Volume", 1.0, "Gallons (UK)", "Pints (UK)", "8"),
            (
                "Volume",
                1.0,
                "Gallons (UK)",
                "Gallons (US)",
                "1.2009499255",
            ),
            ("Volume", 1.0, "Cubic meters", "Liters", "1000"),
            ("Area", 1.0, "Acres", "Square feet", "43560"),
            ("Area", 1.0, "Square miles", "Acres", "640"),
            ("Area", 1.0, "Square feet", "Square inches", "144"),
            ("Area", 1.0, "Hectares", "Acres", "2.47105381467"),
            ("Area", 1.0, "Square kilometers", "Hectares", "100"),
            ("Speed", 60.0, "Miles per hour", "Feet per second", "88"),
            ("Speed", 1.0, "Knots", "Kilometers per hour", "1.852"),
            (
                "Speed",
                10.0,
                "Meters per second",
                "Kilometers per hour",
                "36",
            ),
            ("Time", 1.0, "Weeks", "Hours", "168"),
            ("Time", 1.0, "Years", "Days", "365.25"),
            ("Time", 1.0, "Days", "Milliseconds", "86400000"),
            ("Data", 1.0, "Gibibytes", "Mebibytes", "1024"),
            ("Data", 1.0, "Bytes", "Bits", "8"),
            ("Data", 1.0, "Gigabits", "Megabytes", "125"),
            ("Data", 500.0, "Gigabytes", "Gibibytes", "465.661287308"),
            ("Energy", 1.0, "Kilowatt-hours", "Kilojoules", "3600"),
            ("Energy", 1.0, "Kilocalories", "Joules", "4184"),
            ("Energy", 1.0, "BTU", "Joules", "1055.05585262"),
            ("Energy", 1.0, "Electronvolts", "Joules", "1.602176634e-19"),
            ("Power", 1.0, "Horsepower (US)", "Watts", "745.699871582"),
            ("Power", 1.0, "Horsepower (metric)", "Watts", "735.49875"),
            (
                "Power",
                100.0,
                "Kilowatts",
                "Horsepower (metric)",
                "135.962161730",
            ),
            ("Pressure", 1.0, "Atmospheres", "PSI", "14.6959487755"),
            ("Pressure", 1.0, "Bar", "Kilopascals", "100"),
            ("Angle", 1.0, "Turns", "Gradians", "400"),
            ("Angle", 1.0, "Degrees", "Arcseconds", "3600"),
        ] {
            let wants = match wants.contains('.') && !wants.contains('e') {
                true => wants.trim_end_matches('0'),
                false => wants,
            };
            assert_eq!(c(kind, v, from, to), wants, "{v} {from} in {to}");
        }
        // There and back is where it was.
        for k in &KINDS {
            for a in k.units {
                for b in k.units {
                    let v = convert(convert(123.456, a, b), b, a);
                    assert!((v - 123.456).abs() < 1e-9, "{} {}", a.name, b.name);
                }
            }
        }
    }
}
