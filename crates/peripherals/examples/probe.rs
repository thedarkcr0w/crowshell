//! What Logitech's devices say about themselves: their features and what those answer to
//! questions that change nothing. With arguments (device, feature, function, bytes in hex):
//! one question.
use crow_peripherals::hidpp::{self, Talk, Usb};

fn main() {
    let devices = crow_win32::hid::devices();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "list") {
        for mut p in crow_peripherals::connected() {
            println!("{:#?}", p.info());
            match p.sheet() {
                Ok(s) => println!("{s:#?}"),
                Err(e) => println!("{e}"),
            }
        }
        return;
    }
    let hex = |s: &String| u16::from_str_radix(s, 16).unwrap_or(0);
    for p in hidpp::speakers(&devices) {
        println!("{:04X} {} {}", p.product, p.name, p.port);
        let mut l = match Usb::open(&p) {
            Ok(l) => l,
            Err(e) => {
                println!("  can't open: {e}");
                continue;
            }
        };
        if !args.is_empty() {
            // Several questions: device feature function [bytes] , ...
            for q in args.split(|a| a == ",") {
                let with: Vec<u8> = q[3..].iter().map(|s| hex(s) as u8).collect();
                let mut t = Talk::new(&mut l, hex(&q[0]) as u8);
                let r = t.call(hex(&q[1]), hex(&q[2]) as u8, &with);
                println!("  {} -> {r:02X?}", q.join(" "));
            }
            continue;
        }
        for n in 1..=3u8 {
            let mut t = Talk::new(&mut l, n);
            println!(" device {n}: {:?}", t.version());
            if let Ok(all) = t.features() {
                for (f, flags, v) in all {
                    println!("   {f:04X} flags {flags:02X} v{v} at {:?}", t.index(f));
                }
            }
        }
        for what in [0x20u8, 0x21, 0x40, 0x41] {
            println!(
                " B5 {what:02X}: {:02X?}",
                hidpp::register(&mut l, 0xB5, true, [what, 0])
            );
        }
        println!(" 02: {:02X?}", hidpp::register(&mut l, 0x02, false, [0, 0]));
    }
}
