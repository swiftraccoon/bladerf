//! Retain a bounded tail of command diagnostics while supervising the process group.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, ExitStatus, Stdio};

use bladerf_worker_process::ChildGroup;

const DIAGNOSTIC_BYTES: usize = 2048;

pub(super) struct MonitorProcess {
    pub(super) group: ChildGroup,
    stderr: UnixStream,
    tail: VecDeque<u8>,
}

impl MonitorProcess {
    pub(super) fn spawn(command: &mut Command, session_lock: &File) -> io::Result<Self> {
        let (stderr, writer) = UnixStream::pair()?;
        stderr.set_nonblocking(true)?;
        // Recovery must see a live native owner even if the dashboard dies.
        // The duplicated description keeps its advisory lock through exec.
        command
            .stdin(session_lock.try_clone()?)
            .stdout(Stdio::null())
            .stderr(OwnedFd::from(writer));
        let group = ChildGroup::spawn(command).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "could not launch {}: {error}",
                    command.get_program().to_string_lossy()
                ),
            )
        })?;
        Ok(Self {
            group,
            stderr,
            tail: VecDeque::with_capacity(DIAGNOSTIC_BYTES),
        })
    }

    pub(super) fn read_stderr(&mut self) -> io::Result<()> {
        let mut buffer = [0; DIAGNOSTIC_BYTES];
        // Bound work per poll so a noisy decoder cannot postpone a stop request.
        for _ in 0..32 {
            let count = match self.stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            let expired = (self.tail.len() + count).saturating_sub(DIAGNOSTIC_BYTES);
            self.tail.drain(..expired);
            self.tail.extend(&buffer[..count]);
        }
        Ok(())
    }

    pub(super) fn failure(&mut self, status: ExitStatus) -> String {
        let text = String::from_utf8_lossy(self.tail.make_contiguous());
        let detail = text.trim();
        if detail.is_empty() {
            format!("monitor exited with {status}")
        } else {
            format!("monitor exited with {status}: {detail}")
        }
    }
}
