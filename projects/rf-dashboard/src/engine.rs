//! Serialize receiver ownership and retain the latest session until replacement or shutdown.

mod monitor;
mod process;

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;

use tempfile::TempDir;

use crate::archive::{Archive, WhenFull};
use crate::evidence::Evidence;
use crate::scan::ScanPlan;

/// Current native visit for observers polling tuning independently of packet history.
#[derive(Clone, Debug)]
pub(crate) struct ActiveVisit {
    pub(crate) directory: PathBuf,
    pub(crate) sweep: bool,
    pub(crate) ordinal: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Running,
    Stopping,
    Stopped,
    Failed,
}

impl Phase {
    fn active(self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Session {
    pub(crate) phase: Phase,
    pub(crate) plan: ScanPlan,
    pub(crate) active_visit: Option<ActiveVisit>,
    pub(crate) processing_visits: usize,
    pub(crate) queue_full: bool,
    pub(crate) storage_wait: bool,
    pub(crate) started_at: Option<SystemTime>,
    pub(crate) ended_at: Option<SystemTime>,
    pub(crate) error: Option<String>,
    pub(crate) output: Option<PathBuf>,
    pub(crate) sweep_evidence: Evidence,
}

pub(crate) struct Engine {
    workspace: PathBuf,
    archive_mib: u64,
    when_full: WhenFull,
    session: Arc<Mutex<Session>>,
    control: Mutex<Control>,
}

#[derive(Default)]
struct Control {
    closed: bool,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    scratch: Option<PathBuf>,
    session_lock: Option<File>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

impl Engine {
    /// Resolve relative worker paths once. No receiver or session opens here.
    #[cfg(test)]
    pub(crate) fn new(workspace: PathBuf) -> io::Result<Self> {
        Self::with_storage(workspace, 256, WhenFull::Stop)
    }

    pub(crate) fn with_storage(
        workspace: PathBuf,
        archive_mib: u64,
        when_full: WhenFull,
    ) -> io::Result<Self> {
        Ok(Self {
            workspace: workspace.canonicalize()?,
            archive_mib,
            when_full,
            session: Arc::default(),
            control: Mutex::default(),
        })
    }

    pub(crate) fn plan(&self) -> ScanPlan {
        lock(&self.session).plan
    }

    pub(crate) fn snapshot(&self) -> Session {
        lock(&self.session).clone()
    }

    pub(crate) fn progress(&self) -> crate::progress::Activity {
        crate::progress::Activity::from(&*lock(&self.session))
    }

    pub(crate) fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Reserve the receiver and wait for the first child to spawn. A running or
    /// draining session returns `AlreadyExists` to each competing client.
    pub(crate) fn start(&self, plan: ScanPlan) -> io::Result<()> {
        let mut control = self.admit(plan)?;
        if lock(&self.session).phase.active() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a monitor is active",
            ));
        }
        plan.preflight(&self.workspace)?;
        self.replace(&mut control, plan)
    }

    /// Drain a running receiver before replacing its plan and evidence session.
    /// An identical plan leaves its sample stream and evidence uninterrupted.
    pub(crate) fn reconfigure(&self, plan: ScanPlan) -> io::Result<()> {
        let mut control = self.admit(plan)?;
        {
            let session = lock(&self.session);
            if session.phase != Phase::Running {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "only a running monitor can change its scan",
                ));
            }
            if session.plan == plan {
                return Ok(());
            }
        }
        plan.preflight(&self.workspace)?;
        {
            let mut session = lock(&self.session);
            if session.phase != Phase::Running {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "monitor finished during sweep planning",
                ));
            }
            session.phase = Phase::Stopping;
            control.stop.store(true, Ordering::Release);
        }
        self.replace(&mut control, plan)
    }

    fn admit(&self, plan: ScanPlan) -> io::Result<MutexGuard<'_, Control>> {
        plan.validate()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let control = lock(&self.control);
        if control.closed {
            return Err(io::Error::other("dashboard is shutting down"));
        }
        Ok(control)
    }

    fn replace(&self, control: &mut Control, plan: ScanPlan) -> io::Result<()> {
        control.release()?;
        *lock(&self.session) = Session {
            phase: Phase::Running,
            plan,
            started_at: Some(SystemTime::now()),
            ..Session::default()
        };
        let result = self.spawn(control, plan);
        if let Err(error) = &result {
            finish(&self.session, Some(error.to_string()));
        }
        result
    }

    fn spawn(&self, control: &mut Control, plan: ScanPlan) -> io::Result<()> {
        let scratch = scratch_directory(&self.workspace)?;
        let directory = scratch.path();
        let session_lock = File::create_new(directory.join("session.lock"))?;
        session_lock.try_lock().map_err(io::Error::other)?;
        let metadata = File::create_new(directory.join("session.json"))?;
        serde_json::to_writer(
            &metadata,
            &serde_json::json!({
                "schema_version": 1, "session_id": crate::view::session_id(&lock(&self.session)), "plan": plan
            }),
        )?;
        metadata.sync_all()?;
        let archive = Archive::with_limits(&self.workspace, self.archive_mib, self.when_full)
            .map_err(io::Error::other)?;
        let resources = monitor::Resources {
            archive,
            session_lock: session_lock.try_clone()?,
        };
        let output = directory.join("monitor");
        if plan.sweep() {
            plan.write_profile(&scratch.path().join("profile.json"))?;
            fs::create_dir(&output)?;
        }
        lock(&self.session).output = Some(output.clone());
        File::open(directory)?.sync_all()?;
        control.session_lock = Some(session_lock);
        // Once a worker can write evidence, only explicit retirement may delete it.
        // In particular, a panicking monitor must not trigger TempDir's destructor.
        control.scratch = Some(scratch.keep());
        control.stop.store(false, Ordering::Release);
        let (ready, started) = mpsc::sync_channel(1);
        let workspace = self.workspace.clone();
        let session = Arc::clone(&self.session);
        let stop = Arc::clone(&control.stop);
        let worker = thread::Builder::new()
            .name("rf-monitor".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(|| {
                    monitor::run(&workspace, plan, &output, &stop, &session, ready, resources)
                });
                match outcome {
                    Ok(result) => finish(&session, result.err().map(|error| error.to_string())),
                    Err(payload) => {
                        finish(&session, Some("monitor thread panicked".into()));
                        std::panic::resume_unwind(payload);
                    }
                }
            })?;
        control.thread = Some(worker);
        started
            .recv()
            .map_err(|_| io::Error::other("monitor failed before startup"))?
    }

    /// Request a stop without waiting for receipt publication or decoder drain.
    pub(crate) fn stop(&self) -> io::Result<()> {
        let control = lock(&self.control);
        let mut session = lock(&self.session);
        if session.phase.active() {
            session.phase = Phase::Stopping;
            control.stop.store(true, Ordering::Release);
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "no monitor is active",
            ))
        }
    }

    /// Close admission, drain and reap the child, then remove this server's scratch tree.
    /// The blocking wait includes the configured stop deadlines and OS reaping.
    /// Drop retries this operation on a best-effort basis.
    pub(crate) fn shutdown(&self) -> io::Result<()> {
        let mut control = lock(&self.control);
        control.closed = true;
        control.stop.store(true, Ordering::Release);
        control.release()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

impl Control {
    fn release(&mut self) -> io::Result<()> {
        if self
            .thread
            .take()
            .is_some_and(|thread| thread.join().is_err())
        {
            self.session_lock = None;
            return Err(io::Error::other("monitor thread panicked"));
        }
        if let Some(scratch) = self.scratch.as_ref() {
            if scratch.join("archive-pending").try_exists()? {
                self.session_lock = None;
                return Err(io::Error::other(format!(
                    "Unarchived results preserved in {}. Recover or move this session before replacing it.",
                    scratch.display()
                )));
            }
            // Retain ownership on a partial filesystem failure so another start
            // cannot abandon the previous capture tree and accumulate a new one.
            match fs::remove_dir_all(scratch) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            self.scratch = None;
            self.session_lock = None;
        }
        Ok(())
    }
}

/// Reserve headroom for the two bounded visit trees, native decoder temporaries,
/// and atomic compression. Recheck while monitoring as other applications share the disk.
fn can_capture(output: &Path) -> io::Result<bool> {
    const FREE_SPACE_RESERVE: u64 = 4 * 1024 * 1024 * 1024;
    for parent in output.ancestors() {
        match nix::sys::statvfs::statvfs(parent) {
            Ok(volume) => {
                return Ok(volume
                    .blocks_available()
                    .saturating_mul(volume.fragment_size())
                    >= FREE_SPACE_RESERVE);
            }
            Err(nix::errno::Errno::ENOENT) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::other("unable to inspect capture filesystem"))
}

fn scratch_directory(workspace: &Path) -> io::Result<TempDir> {
    let parent = workspace.join("artifacts/rf-dashboard");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&parent)?;
    tempfile::Builder::new()
        .prefix("session-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

fn finish(session: &Mutex<Session>, error: Option<String>) {
    let mut session = lock(session);
    session.phase = if error.is_some() {
        Phase::Failed
    } else {
        Phase::Stopped
    };
    session.active_visit = None;
    session.processing_visits = 0;
    session.queue_full = false;
    session.error = error;
    session.ended_at = Some(SystemTime::now());
}

#[cfg(test)]
mod tests;
