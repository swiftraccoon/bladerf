use std::io;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use nix::errno::Errno;
#[cfg(unix)]
use nix::sys::signal::{Signal, kill, killpg};
#[cfg(unix)]
use nix::unistd::Pid;

#[derive(Debug)]
struct Leader {
    child: Child,
    group_active: bool,
}

impl Leader {
    fn signal_group(&mut self) -> io::Result<()> {
        if self.group_active {
            #[cfg(unix)]
            {
                let pid = child_pid(&self.child)?;
                match killpg(pid, Signal::SIGKILL) {
                    Ok(()) | Err(Errno::ESRCH) => (),
                    Err(error) => return Err(io::Error::from(error)),
                }
            }
            self.group_active = false;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn child_pid(child: &Child) -> io::Result<Pid> {
    i32::try_from(child.id())
        .map(Pid::from_raw)
        .map_err(|_| io::Error::other("child identifier exceeds the platform range"))
}

/// Owns a single child and its private process group on Unix.
///
/// A successful shutdown signals remaining group members before reaping the
/// leader on platforms with non-reaping exit observation. Other platforms
/// observe the exit by reaping the leader. Workers on those platforms must
/// close their inherited pipes and exit without leaving descendants.
///
/// The default value owns no process. [`Self::terminate`] reports cleanup
/// failures and supports retries. Drop makes a final best-effort kill and wait
/// and can block while the OS reaps the child.
#[derive(Debug, Default)]
pub struct ChildGroup(Option<Leader>);

impl ChildGroup {
    /// Spawn `command` as a new process-group leader on Unix. Stdio and
    /// environment setup are supplied by the caller.
    ///
    /// # Errors
    ///
    /// Returns the operating system error if the child could not be started.
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        Ok(Self(Some(Leader {
            child: command.spawn()?,
            group_active: cfg!(unix),
        })))
    }

    /// Take ownership of the child's piped stdin, if still present.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.0.as_mut()?.child.stdin.take()
    }

    /// Take ownership of the child's piped stdout, if still present.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.0.as_mut()?.child.stdout.take()
    }

    /// Whether the leader is absent or its status has already been reaped.
    #[must_use]
    pub fn is_reaped(&self) -> bool {
        self.0.is_none()
    }

    /// Whether this owner still needs to signal its Unix process group.
    #[must_use]
    pub fn owns_group(&self) -> bool {
        self.0.as_ref().is_some_and(|leader| leader.group_active)
    }

    /// Request that the leader handle SIGINT and shut down its own children.
    /// Retains ownership for later polling or forced termination.
    ///
    /// # Errors
    ///
    /// Returns an operating system error if the unreaped leader cannot be signaled.
    #[cfg(unix)]
    pub fn interrupt(&self) -> io::Result<()> {
        if let Some(leader) = &self.0 {
            match kill(child_pid(&leader.child)?, Signal::SIGINT) {
                Ok(()) | Err(Errno::ESRCH) => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Observe an exit once, cleaning up the group before returning its status.
    /// A live process returns `None` immediately.
    ///
    /// # Errors
    ///
    /// Returns an error if the leader is already reaped or exit observation,
    /// group cleanup or reaping fails.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = observe_exit(self.leader()?, None)?;
        if status.is_some() {
            self.0 = None;
        }
        Ok(status)
    }

    fn leader(&mut self) -> io::Result<&mut Leader> {
        self.0
            .as_mut()
            .ok_or_else(|| io::Error::other("worker leader already reaped"))
    }

    /// Wait for an orderly exit until a transaction's absolute deadline.
    ///
    /// On supported Unix targets the unreaped leader pins the group identifier
    /// during descendant cleanup. An ambiguous group signal retains ownership
    /// for a later [`Self::terminate`] attempt.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::TimedOut`] if the deadline expires, or an
    /// operating system error if exit observation, signaling or reaping fails.
    pub fn wait_until(&mut self, deadline: Instant) -> io::Result<ExitStatus> {
        let leader = self.leader()?;
        loop {
            remaining(deadline)?;
            if let Some(status) = observe_exit(leader, Some(deadline))? {
                self.0 = None;
                // Some platforms can only observe the exit by reaping the
                // leader. Release its group ownership even when the reply is late.
                remaining(deadline)?;
                return Ok(status);
            }
            thread::sleep(remaining(deadline)?.min(Duration::from_millis(2)));
        }
    }

    /// Terminate the group and reap its leader. A reaped child succeeds
    /// immediately. Direct kill/wait can block beyond a transaction deadline.
    ///
    /// # Errors
    ///
    /// Returns a signaling or reaping failure with the process still owned.
    /// When group signaling fails the leader stays unreaped, anchoring the PID
    /// for a safe retry.
    pub fn terminate(&mut self) -> io::Result<()> {
        self.terminate_with(Leader::signal_group)
    }

    fn terminate_with(
        &mut self,
        signal: impl FnOnce(&mut Leader) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(leader) = self.0.as_mut() else {
            return Ok(());
        };
        signal(leader)?;
        if let Err(error) = leader.child.kill()
            && !missing_process(&error)
        {
            return Err(error);
        }
        leader.child.wait()?;
        self.0 = None;
        Ok(())
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "worker exit deadline expired",
        ));
    }
    Ok(remaining)
}

fn missing_process(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::NotFound
    ) {
        return true;
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(Errno::ESRCH as i32)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(any(
    target_os = "android",
    target_os = "freebsd",
    target_os = "haiku",
    all(target_os = "linux", not(target_env = "uclibc"))
))]
fn observe_exit(leader: &mut Leader, deadline: Option<Instant>) -> io::Result<Option<ExitStatus>> {
    use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
    let status = waitid(
        Id::Pid(child_pid(&leader.child)?),
        WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT,
    )?;
    if let Some(deadline) = deadline {
        remaining(deadline)?;
    }
    match status {
        WaitStatus::StillAlive => Ok(None),
        WaitStatus::Exited(_, _) | WaitStatus::Signaled(_, _, _) => {
            leader.signal_group()?;
            leader.child.wait().map(Some)
        }
        other => Err(io::Error::other(format!(
            "unexpected worker wait status {other:?}"
        ))),
    }
}

#[cfg(not(any(
    target_os = "android",
    target_os = "freebsd",
    target_os = "haiku",
    all(target_os = "linux", not(target_env = "uclibc"))
)))]
fn observe_exit(leader: &mut Leader, _deadline: Option<Instant>) -> io::Result<Option<ExitStatus>> {
    leader.child.try_wait()
}

impl Drop for ChildGroup {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    #[test]
    fn ambiguous_group_signal_retains_leader_through_retry() {
        let mut process = ChildGroup::spawn(Command::new("sleep").arg("30")).unwrap();
        let id = process.0.as_ref().unwrap().child.id();
        for _ in 0..2 {
            let error = process
                .terminate_with(|_| Err(io::ErrorKind::PermissionDenied.into()))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(process.0.as_ref().unwrap().child.id(), id);
            assert!(process.owns_group());
        }
        process.terminate().unwrap();
        assert!(process.is_reaped());
        process.terminate().unwrap();
    }

    #[test]
    fn polled_leader_handles_interrupt_before_reaping() {
        let mut process = ChildGroup::spawn(
            Command::new("sh")
                .args([
                    "-c",
                    "trap 'exit 23' INT; echo ready; while :; do sleep 0.02; done",
                ])
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut ready = String::new();
        BufReader::new(process.take_stdout().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        assert_eq!(process.try_wait().unwrap(), None);
        process.interrupt().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = process.try_wait().unwrap() {
                assert_eq!(status.code(), Some(23));
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(process.is_reaped());
        process.interrupt().unwrap();
        assert!(process.try_wait().is_err());
    }

    #[test]
    fn expiry_retains_leader_and_termination_closes_descendant_pipe() {
        let mut process = ChildGroup::spawn(
            Command::new("sh")
                .args(["-c", "sleep 30 & echo ready; wait"])
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut reader = BufReader::new(process.take_stdout().unwrap());
        let mut ready = String::new();
        reader.read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        let error = process.wait_until(Instant::now()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(process.owns_group());
        process.terminate().unwrap();
        let mut worker = crate::IoWorker::spawn("pipe-eof", move || {
            assert_eq!(reader.read(&mut [0_u8]).unwrap(), 0);
        })
        .unwrap();
        worker.finish(Duration::from_secs(2)).unwrap();
    }

    #[cfg(any(
        target_os = "android",
        target_os = "freebsd",
        target_os = "haiku",
        all(target_os = "linux", not(target_env = "uclibc")),
    ))]
    #[test]
    fn orderly_exit_preserves_status_and_closes_inherited_pipes() {
        let mut process = ChildGroup::spawn(
            Command::new("sh")
                .args(["-c", "sleep 30 & exit 7"])
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut output = process.take_stdout().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        assert_eq!(process.wait_until(deadline).unwrap().code(), Some(7));
        assert!(process.is_reaped());
        let mut reader = crate::IoWorker::spawn("inherited-pipe", move || {
            assert_eq!(output.read(&mut [0_u8]).unwrap(), 0);
        })
        .unwrap();
        reader.finish(Duration::from_secs(2)).unwrap();
    }
}
