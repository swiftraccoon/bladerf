//! Schedule acquisition against a bounded backlog of decoder and archive work.

mod continuous;
mod visit;

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::{Duration, Instant};

use super::{ActiveVisit, Session, can_capture, lock};
use crate::archive::Archive;
use crate::scan::{self, ScanPlan};
use crate::sweep;
use visit::{Stage, Visit};

const POLL: Duration = Duration::from_millis(50);
const VISIT_SLOTS: usize = 2;

pub(super) struct Resources {
    pub(super) archive: Archive,
    pub(super) session_lock: fs::File,
}

struct Monitor<'a> {
    workspace: &'a Path,
    output: &'a Path,
    plan: ScanPlan,
    session: &'a Mutex<Session>,
    stop: &'a AtomicBool,
    resources: Resources,
    session_id: u128,
}

pub(super) fn run(
    workspace: &Path,
    plan: ScanPlan,
    output: &Path,
    stop: &AtomicBool,
    session: &Mutex<Session>,
    ready: SyncSender<io::Result<()>>,
    resources: Resources,
) -> io::Result<()> {
    let start = || {
        if !can_capture(output)? {
            return Err(io::Error::other(
                "insufficient free disk space to start capture",
            ));
        }
        let monitor = Monitor {
            workspace,
            output,
            plan,
            session,
            stop,
            resources,
            session_id: crate::view::session_id(&lock(session)),
        };
        // Reserve the recovery marker while the disk still has headroom. Even
        // a later ENOSPC must leave the outstanding source protected on shutdown.
        let directory = output
            .parent()
            .ok_or_else(|| io::Error::other("monitor has no session directory"))?;
        let marker = directory.join("archive-pending");
        fs::File::create_new(&marker)?.sync_all()?;
        fs::File::open(directory)?.sync_all()?;
        let first = match monitor.spawn(1) {
            Ok(visit) => visit,
            Err(error) => {
                fs::remove_file(marker)?;
                return Err(error);
            }
        };
        monitor.status(Some(&first.info), 0, false, false);
        Ok((monitor, first))
    };
    let (monitor, first) = match start() {
        Ok(pair) => pair,
        Err(error) => {
            let _ = ready.send(Err(io::Error::new(error.kind(), error.to_string())));
            return Err(error);
        }
    };
    let _ = ready.send(Ok(()));
    let outcome = if plan.sweep() {
        monitor.visits(first)
    } else {
        monitor.continuous(first)
    };
    // A worker may fail before its output is created. In that case the next
    // session can proceed without an operator recovering an empty directory.
    let empty = match fs::read_dir(output) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    if empty {
        fs::remove_file(output.with_file_name("archive-pending"))?;
    } else if outcome.is_ok() {
        return Err(io::Error::other("capture ended with unretired visit data"));
    }
    outcome
}

impl Monitor<'_> {
    fn spawn(&self, ordinal: u64) -> io::Result<Visit> {
        let sweep = self.plan.sweep() && (!self.plan.rolling() || ordinal.is_multiple_of(2));
        let directory = if self.plan.sweep() {
            self.output.join(format!("visit-{ordinal:08}"))
        } else {
            self.output.to_owned()
        };
        let mut command = if sweep {
            let profile = self.output.with_file_name("profile.json");
            scan::sweep_command(self.workspace, &profile, &directory)
        } else {
            self.plan.rolling_command(self.workspace, &directory)
        };
        Visit::spawn(
            command.current_dir(self.workspace),
            &self.resources.session_lock,
            ActiveVisit {
                directory,
                ordinal,
                sweep,
            },
        )
    }

    fn status(
        &self,
        active: Option<&ActiveVisit>,
        pending: usize,
        queue_full: bool,
        storage_wait: bool,
    ) {
        let mut session = lock(self.session);
        session.active_visit = active.cloned();
        session.processing_visits = pending;
        session.queue_full = queue_full;
        session.storage_wait = storage_wait;
    }

    /// Keep receiver and decoder processes owned until exit. A slow decoder can
    /// fill the two slots, at which point capture waits for a durable retirement.
    fn visits(&self, first: Visit) -> io::Result<()> {
        let mut jobs = vec![first];
        let mut ordinal = 1;
        let mut failure = None;
        let mut drain = None;
        let mut save_failed = false;
        loop {
            if failure.is_some() || self.stop.load(Ordering::Acquire) {
                drain.get_or_insert_with(Instant::now);
            }
            for visit in &mut jobs {
                if let Err(error) = visit.poll(drain, self.plan.lora.then_some(self.plan.lora_hz)) {
                    visit.stage = Stage::Failed;
                    failure.get_or_insert(error);
                }
            }
            let finishing =
                drain.is_some() || failure.is_some() || self.stop.load(Ordering::Acquire);
            let acquiring = jobs.iter().find(|job| job.stage == Stage::Acquiring);
            let full = jobs.len() == VISIT_SLOTS && acquiring.is_none();
            let mut low_disk = false;
            if !finishing && acquiring.is_none() && !full {
                match can_capture(self.output) {
                    Ok(true) => {
                        ordinal = next(ordinal)?;
                        match self.spawn(ordinal) {
                            Ok(visit) => jobs.push(visit),
                            Err(error) => {
                                failure.get_or_insert(error);
                            }
                        }
                    }
                    Ok(false) => low_disk = true,
                    Err(error) => {
                        failure.get_or_insert(error);
                    }
                }
            }
            let active = jobs.iter().find(|job| job.stage == Stage::Acquiring);
            self.status(
                active.map(|job| &job.info),
                jobs.len() - usize::from(active.is_some()),
                full && !finishing,
                low_disk,
            );

            if let Some(index) = jobs.iter().position(|visit| visit.stage.terminal()) {
                let visit = jobs.remove(index);
                if visit.stage == Stage::Complete
                    && !save_failed
                    && let Err(error) = self.collect(&visit.info)
                {
                    save_failed = true;
                    failure.get_or_insert(error);
                }
                continue;
            }
            if jobs.is_empty() && (finishing || failure.is_some()) {
                return failure.map_or(Ok(()), Err);
            }
            thread::sleep(POLL);
        }
    }

    fn collect(&self, visit: &ActiveVisit) -> io::Result<()> {
        let first_report =
            scan::first_report(self.plan, visit.ordinal).map_err(io::Error::other)?;
        let reports = self
            .resources
            .archive
            .store(self.session_id, visit, &self.plan, first_report)
            .map_err(io::Error::other)?;
        {
            let mut session = lock(self.session);
            for report in reports {
                sweep::record_pass(&mut session.sweep_evidence, report)
                    .map_err(io::Error::other)?;
            }
        }
        fs::remove_dir_all(&visit.directory)
    }
}

fn next(value: u64) -> io::Result<u64> {
    value
        .checked_add(1)
        .ok_or_else(|| io::Error::other("session counter overflow"))
}
