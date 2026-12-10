//! `println!` and the like that never end the program. The standard library's panic when nobody
//! reads what is written any more: when the script or the terminal that started a program has
//! gone, with the pipe it had made for it, the next line for the log would take the program
//! along. What can't be written is not written.
//!
//! They have the names of the standard ones, which they take the place of in every crate that
//! says `#[macro_use] extern crate crow_win32;`.

use std::fmt::Arguments;
use std::io::Write;

#[doc(hidden)]
pub fn out(what: Arguments<'_>, end: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_fmt(what).and_then(|()| o.write_all(end.as_bytes()));
}

#[doc(hidden)]
pub fn err(what: Arguments<'_>, end: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_fmt(what).and_then(|()| e.write_all(end.as_bytes()));
}

#[macro_export]
macro_rules! print {
    ($($a:tt)*) => { $crate::say::out(::core::format_args!($($a)*), "") };
}

#[macro_export]
macro_rules! println {
    () => { $crate::say::out(::core::format_args!(""), "\n") };
    ($($a:tt)*) => { $crate::say::out(::core::format_args!($($a)*), "\n") };
}

#[macro_export]
macro_rules! eprint {
    ($($a:tt)*) => { $crate::say::err(::core::format_args!($($a)*), "") };
}

#[macro_export]
macro_rules! eprintln {
    () => { $crate::say::err(::core::format_args!(""), "\n") };
    ($($a:tt)*) => { $crate::say::err(::core::format_args!($($a)*), "\n") };
}
