//! A thread for slow work, with a COM apartment: it does jobs one after another, ends when
//! there has been nothing to do for a moment, and starts again with the next one. The desktop
//! is open all day and rarely needs any.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const LINGER: Duration = Duration::from_secs(5);

pub struct Worker<J> {
    name: &'static str,
    shared: Arc<Shared<J>>,
}

struct Shared<J> {
    state: Mutex<State<J>>,
    more: Condvar,
    linger: Duration,
    run: Box<dyn Fn(J) + Send + Sync>,
    /// Called when the thread ends.
    ended: Box<dyn Fn() + Send + Sync>,
}

struct State<J> {
    jobs: VecDeque<J>,
    /// A thread is there and will take the jobs.
    running: bool,
}

impl<J> Shared<J> {
    fn lock(&self) -> MutexGuard<'_, State<J>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does jobs until there are no more.
    fn work(&self) {
        let mut state = self.lock();
        loop {
            while let Some(job) = state.jobs.pop_front() {
                drop(state);
                (self.run)(job);
                state = self.lock();
            }
            let waited = self.more.wait_timeout(state, self.linger);
            let (s, timeout) = waited.unwrap_or_else(PoisonError::into_inner);
            state = s;
            if timeout.timed_out() && state.jobs.is_empty() {
                // Under the lock: a job pushed from now on starts another thread.
                state.running = false;
                (self.ended)();
                return;
            }
        }
    }
}

impl<J: Send + 'static> Worker<J> {
    pub fn new(name: &'static str, run: impl Fn(J) + Send + Sync + 'static) -> Self {
        Self::ending(name, run, || ())
    }

    /// The same, and `ended` is called when there has been nothing to do for a moment.
    pub fn ending(
        name: &'static str,
        run: impl Fn(J) + Send + Sync + 'static,
        ended: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::lingering(name, LINGER, run, ended)
    }

    fn lingering(
        name: &'static str,
        linger: Duration,
        run: impl Fn(J) + Send + Sync + 'static,
        ended: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let state = Mutex::new(State {
            jobs: VecDeque::new(),
            running: false,
        });
        let shared = Arc::new(Shared {
            state,
            more: Condvar::new(),
            linger,
            run: Box::new(run),
            ended: Box::new(ended),
        });
        Self { name, shared }
    }

    /// Does `job` after the ones before it; false when no thread could be started for it.
    pub fn push(&self, job: J) -> bool {
        self.add(job, false)
    }

    /// Does `job` before all others that wait.
    pub fn push_first(&self, job: J) -> bool {
        self.add(job, true)
    }

    fn add(&self, job: J, first: bool) -> bool {
        let mut state = self.shared.lock();
        match first {
            true => state.jobs.push_front(job),
            false => state.jobs.push_back(job),
        }
        if state.running {
            self.shared.more.notify_one();
            return true;
        }
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name(self.name.into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                shared.work();
            });
        match spawned {
            Ok(_) => state.running = true,
            Err(e) => {
                match first {
                    true => state.jobs.pop_front(),
                    false => state.jobs.pop_back(),
                };
                eprintln!("{} not started: {e}", self.name);
            }
        }
        state.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn works_again_after_it_ended() {
        let (tx, rx) = channel();
        let linger = Duration::from_millis(5);
        let run = move |n: u32| {
            let _ = tx.send((n, std::thread::current().id()));
        };
        let w = Worker::lingering("test", linger, run, || ());
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(w.push(1) && w.push(2));
        let (first, second) = (next(), next());
        assert_eq!((first.0, second.0), (1, 2));
        while w.shared.lock().running {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(w.push(3));
        let third = next();
        assert_eq!(third.0, 3);
        assert_ne!(third.1, second.1);
    }
}
