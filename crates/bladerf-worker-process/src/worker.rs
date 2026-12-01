use std::error::Error;
use std::fmt;
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Failed attempt to finish an I/O thread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinError {
    /// The thread is still owned and its join can be retried.
    TimedOut,
    /// The thread panicked and has been joined.
    Panicked,
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TimedOut => "I/O worker completion timed out",
            Self::Panicked => "I/O worker panicked",
        })
    }
}

impl Error for JoinError {}

#[derive(Debug)]
struct Running {
    handle: JoinHandle<()>,
    done: Receiver<()>,
}

/// A single owned IPC thread. The default value owns no thread.
///
/// Call [`Self::finish`] after closing the request channel or child pipes.
/// Dropping an unjoined handle detaches the thread.
#[derive(Debug, Default)]
pub struct IoWorker(Option<Running>);

impl IoWorker {
    /// Start a named thread to service the client's pipes.
    ///
    /// # Errors
    ///
    /// Returns the operating system error if the thread could not be created.
    pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let (notify, done) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                work();
                let _ = notify.send(());
            })?;
        Ok(Self(Some(Running { handle, done })))
    }

    /// Whether the caller holds no outstanding join handle.
    #[must_use]
    pub fn is_joined(&self) -> bool {
        self.0.is_none()
    }

    /// Wait up to `timeout` for the pipe service to return, then join its thread.
    ///
    /// The thread and its completion channel stay paired on timeout. Subsequent
    /// calls succeed immediately after the handle has been joined.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::TimedOut`] if the worker still owns its task,
    /// or [`JoinError::Panicked`] if the thread unwound during the task.
    pub fn finish(&mut self, timeout: Duration) -> Result<(), JoinError> {
        let Some(running) = self.0.take() else {
            return Ok(());
        };
        if let Err(RecvTimeoutError::Timeout) = running.done.recv_timeout(timeout) {
            self.0 = Some(running);
            return Err(JoinError::TimedOut);
        }
        // The sender is private to the worker. It either signaled after the
        // task returned or disconnected on unwind. Joining distinguishes them.
        running.handle.join().map_err(|_| JoinError::Panicked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_retains_join_and_panic_consumes_it() {
        let (release, blocked) = mpsc::channel();
        let mut worker = IoWorker::spawn("failing-task", move || {
            blocked.recv().unwrap();
            panic!("simulated worker failure")
        })
        .unwrap();
        assert_eq!(worker.finish(Duration::ZERO), Err(JoinError::TimedOut));
        assert!(!worker.is_joined());
        release.send(()).unwrap();
        assert_eq!(
            worker.finish(Duration::from_secs(2)),
            Err(JoinError::Panicked)
        );
        assert!(worker.is_joined());
        worker.finish(Duration::ZERO).unwrap();
    }
}
