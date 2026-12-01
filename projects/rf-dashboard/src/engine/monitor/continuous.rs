//! Archive continuous segment releases before acknowledging producer retirement.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Instant;

use serde::Deserialize;

use super::visit::{Stage, Visit};
use super::{Monitor, POLL, lock, next};
use crate::{evidence, sweep};

#[derive(Deserialize)]
struct Summary {
    published_segments: u64,
}

impl Monitor<'_> {
    pub(super) fn continuous(&self, mut worker: Visit) -> io::Result<()> {
        let mut published = 0;
        let mut drain = None;
        let mut boundary_sent = false;
        let mut low_disk = false;
        let mut save_error = None;
        loop {
            if !low_disk && !self.stop.load(Ordering::Acquire) {
                low_disk = !super::can_capture(self.output)?;
            }
            if low_disk || save_error.is_some() || self.stop.load(Ordering::Acquire) {
                drain.get_or_insert_with(Instant::now);
                if !boundary_sent {
                    boundary_sent = request_boundary(self.output)?;
                }
            }
            // Poll exit before the receipts: a successful child can publish its
            // last segment and exit while this thread is reading an earlier one.
            let status = worker.poll(drain, None);
            if save_error.is_none() {
                // Give stop and disk checks a turn even if archived packets arrive
                // faster than the consumer can write them. After exit, drain the tail.
                let batch = if worker.stage == Stage::Complete {
                    usize::MAX
                } else {
                    8
                };
                let saved = self.collect_releases(&mut published, batch);
                if let Err(error) = saved {
                    save_error = Some(error);
                }
            }
            if let Err(error) = status {
                return Err(save_error.unwrap_or(error));
            }
            if worker.stage == Stage::Complete {
                if let Some(error) = save_error {
                    return Err(error);
                }
                let summary: Summary =
                    evidence::read_json(&self.output.join("run.json"), 16 * 1024 * 1024)
                        .map_err(io::Error::other)?
                        .ok_or_else(|| {
                            io::Error::other("continuous monitor exited without its final receipt")
                        })?;
                if summary.published_segments != published {
                    return Err(io::Error::other(
                        "continuous monitor exited with unarchived segments",
                    ));
                }
                fs::remove_dir_all(self.output)?;
                if low_disk {
                    return Err(io::Error::other(
                        "capture stopped at the free disk reserve; decoded segments were archived",
                    ));
                }
                return Ok(());
            }
            self.status(
                (worker.stage == Stage::Acquiring).then_some(&worker.info),
                usize::from(worker.stage == Stage::Decoding),
                false,
                low_disk,
            );
            thread::sleep(POLL);
        }
    }

    fn collect_releases(&self, published: &mut u64, batch: usize) -> io::Result<()> {
        for _ in 0..batch {
            let ordinal = next(*published)?;
            let segment = self.output.join("segments").join(format!("{ordinal:06}"));
            if !segment.join("release.json").try_exists()? {
                return Ok(());
            }
            let report = self
                .resources
                .archive
                .store_rolling_segment(self.session_id, self.output, ordinal, &self.plan)
                .map_err(io::Error::other)?;
            sweep::record_pass(&mut lock(self.session).sweep_evidence, report)
                .map_err(io::Error::other)?;
            fs::File::create_new(segment.join("archive.ack"))?;
            *published = ordinal;
        }
        Ok(())
    }
}

/// Native startup can validate decoders before creating the output directory.
fn request_boundary(output: &Path) -> io::Result<bool> {
    match fs::File::create_new(output.join("finish")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
