//! A program that works for this one without a window and ends with it, whatever happens: the
//! engine of the PC helper.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgenrandom>

use std::io::Error;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
use windows::core::PCWSTR;

/// A job, which ends what is in it when the last handle to it closes.
struct Job(HANDLE);

// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}

impl Job {
    fn new() -> crate::Result<Self> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: an unnamed job of ours; the structure is the one this class takes, of its
        // size, and outlives the call.
        unsafe {
            let job = Self(CreateJobObjectW(None, PCWSTR::null())?);
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
            Ok(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: ours, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Ends when dropped, and when this process ends.
pub struct Child {
    process: std::process::Child,
    #[expect(dead_code, reason = "ends what is in it when dropped")]
    job: Job,
}

impl Child {
    /// Starts it, below everything else in priority. Its environment is this program's but for
    /// the variables that begin with `without`, and `env`; what it says goes to the file `log`.
    pub fn start(
        program: &Path,
        args: &[String],
        env: &[(&str, &str)],
        without: &str,
        log: &Path,
    ) -> std::io::Result<Self> {
        let words = |e: crate::Error| Error::other(e.message());
        let job = Job::new().map_err(words)?;
        let out = std::fs::File::create(log)?;
        let mut c = Command::new(program);
        c.args(args)
            .current_dir(program.parent().unwrap_or(Path::new(".")))
            .creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0)
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out);
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with(without) {
                c.env_remove(k);
            }
        }
        let mut process = c.envs(env.iter().copied()).spawn()?;
        // SAFETY: both handles are live.
        let joined = unsafe { AssignProcessToJobObject(job.0, HANDLE(process.as_raw_handle())) };
        if let Err(e) = joined {
            let _ = process.kill();
            return Err(words(e));
        }
        Ok(Self { process, job })
    }

    /// Its exit code, once it ended.
    pub fn ended(&mut self) -> Option<u32> {
        let s = self.process.try_wait().ok()??;
        Some(s.code().unwrap_or(1) as u32)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Letters and digits nobody can guess.
pub fn secret() -> String {
    let mut b = [0u8; 24];
    // SAFETY: fills the buffer it is given.
    let r = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    // Nothing may be guarded by zeros.
    assert!(r.is_ok(), "no random numbers: {r:?}");
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_when_dropped() {
        let log = std::env::temp_dir().join(format!("crow-child-{}", std::process::id()));
        let ping = crate::elevated::system32("ping.exe");
        let args = ["-n", "30", "127.0.0.1"].map(String::from);
        let mut c = Child::start(Path::new(&ping), &args, &[], "LLAMA_", &log).unwrap();
        let pid = c.process.id();
        assert_eq!(c.ended(), None);
        drop(c);
        let all = crate::procs::snapshot().unwrap();
        let ping = |p: &&crate::procs::Entry| p.pid == pid && p.exe.starts_with("ping");
        assert!(all.iter().find(ping).is_none());
        let _ = std::fs::remove_file(log);
    }

    #[test]
    fn secrets_differ() {
        let (a, b) = (secret(), secret());
        assert_eq!(a.len(), 48);
        assert_ne!(a, b);
    }
}
