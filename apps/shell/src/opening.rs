//! Opening programs, files and addresses, on a thread of their own. Windows' shell may take its
//! time with it: it waits for the answer when a program asks for an administrator, for a
//! server that is off, for a drive that starts up. The dock would be stuck meanwhile, and after
//! half a minute its supervisor would start another one in its place.
//!
//! What doesn't open is said in a banner ([`crate::failed`]).

use crow_win32::{Result, shell};

/// Does `f`, which opens `what` (for the banner). An error only where there is no thread.
pub fn later(what: &str, f: impl FnOnce() -> Result<()> + Send + 'static) -> Result<()> {
    let name = what.to_string();
    let work = move || {
        let _com = crow_win32::com::init_sta();
        if let Err(e) = f() {
            crate::failed(&name, &e);
        }
    };
    std::thread::Builder::new()
        .name("opening".into())
        .spawn(work)
        .map(|_| ())
        .map_err(|_| crow_win32::Error::from_thread())
}

/// [`shell::open`].
pub fn open(target: &str) -> Result<()> {
    let t = target.to_string();
    later(target, move || shell::open(&t))
}

/// [`shell::open_app`].
pub fn open_app(parsing: &str) -> Result<()> {
    let p = parsing.to_string();
    later(parsing, move || shell::open_app(&p))
}

/// [`shell::run`].
pub fn run(program: &str, args: &str) -> Result<()> {
    let (p, a) = (program.to_string(), args.to_string());
    later(program, move || shell::run(&p, &a))
}

/// [`shell::run_as`].
pub fn run_as(program: &str, args: &str) -> Result<()> {
    let (p, a) = (program.to_string(), args.to_string());
    later(program, move || shell::run_as(&p, &a))
}
