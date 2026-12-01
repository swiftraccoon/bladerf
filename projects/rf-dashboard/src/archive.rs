//! Durable, bounded storage for translated signals. One completed visit or
//! continuous rolling segment produces one gzip JSON Lines file when useful
//! records exist. Scratch may be retired only after successful publication.

mod files;
mod records;
mod staging;
#[cfg(test)]
mod tests;

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::engine::ActiveVisit;
use crate::evidence::Segment;
use crate::scan::{MIXED_SEGMENTS, ScanPlan};
use files::Key;

const MIB: u64 = 1024 * 1024;
const MAX_CHUNKS: usize = 4096;

/// Action when the next decoded batch would exceed the retention budget.
#[derive(Clone, Copy, Debug, Default, clap::ValueEnum)]
pub(crate) enum WhenFull {
    #[default]
    Stop,
    Rotate,
}

pub(crate) struct Archive {
    directory: PathBuf,
    committed_bytes: u64,
    staging_bytes: u64,
    max_chunks: usize,
    when_full: WhenFull,
}

pub(crate) struct ArchivePage {
    pub(crate) entries: Vec<ArchiveEntry>,
    pub(crate) next: Option<String>,
}

pub(crate) struct ArchiveEntry {
    pub(crate) name: String,
    pub(crate) bytes: u64,
    allocated_bytes: u64,
    pub(crate) session_id: u128,
    pub(crate) ordinal: u64,
    pub(crate) segment: bool,
}

impl Archive {
    pub(crate) fn open(workspace: &Path) -> Result<Self> {
        Self::with_limits(workspace, 256, WhenFull::Stop)
    }

    pub(crate) fn with_limits(
        workspace: &Path,
        archive_mib: u64,
        when_full: WhenFull,
    ) -> Result<Self> {
        ensure!(
            (2..=1_048_576).contains(&archive_mib),
            "archive size must be 2–1048576 MiB"
        );
        let budget = archive_mib * MIB;
        let staging_bytes = (budget / 8).min(32 * MIB);
        let directory = workspace.join("artifacts/rf-dashboard/archive");
        let new_directory = !directory.try_exists()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        if new_directory {
            // Persist the newly created archive entry and any new artifact ancestors.
            for parent in directory.ancestors().skip(1).take(3) {
                File::open(parent)?.sync_all()?;
            }
        }
        let properties = fs::symlink_metadata(&directory)?;
        ensure!(
            properties.is_dir() && properties.permissions().mode() & 0o077 == 0,
            "decoded archive needs a private directory"
        );
        Ok(Self {
            directory,
            committed_bytes: budget - staging_bytes,
            staging_bytes,
            when_full,
            max_chunks: MAX_CHUNKS,
        })
    }

    /// Read up to 100 committed chunks in descending order, strictly before the cursor.
    pub(crate) fn page(&self, before: Option<&str>) -> Result<ArchivePage> {
        ensure!(
            before.is_none_or(|name| Key::parse(name).is_some()),
            "invalid archive cursor"
        );
        let lock = File::open(&self.directory)?;
        lock.lock_shared()?;
        let mut entries: Vec<_> = files::entries(&self.directory)?
            .into_iter()
            .filter(|entry| before.is_none_or(|name| entry.name.as_str() < name))
            .take(101)
            .collect();
        let next = if entries.len() > 100 {
            entries.truncate(100);
            entries.last().map(|entry| entry.name.clone())
        } else {
            None
        };
        Ok(ArchivePage { entries, next })
    }

    #[cfg(test)]
    pub(crate) fn entries(&self) -> Result<Vec<ArchiveEntry>> {
        Ok(self.page(None)?.entries)
    }

    /// An open chunk remains readable if the storage quota later evicts its name.
    pub(crate) fn file(&self, name: &str) -> io::Result<File> {
        Key::parse(name).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid archive filename")
        })?;
        files::open(&self.directory.join(name))
    }

    /// Commit every decoded row, verifying native coverage before allowing cleanup.
    pub(crate) fn store(
        &self,
        session_id: u128,
        visit: &ActiveVisit,
        plan: &ScanPlan,
        first_report: u64,
    ) -> Result<Vec<Segment>> {
        let key = Key {
            session_id,
            ordinal: visit.ordinal,
            segment: false,
        };
        self.commit(key, |sink| {
            if visit.sweep {
                return Ok(vec![records::sweep(
                    &visit.directory,
                    first_report,
                    plan,
                    sink,
                )?]);
            }
            let mut segments = Vec::new();
            for offset in 0..u64::from(MIXED_SEGMENTS) {
                let report = first_report
                    .checked_add(offset)
                    .context("archive report overflow")?;
                let mut segment =
                    records::rolling(&visit.directory, offset + 1, report, plan, sink)?;
                segment.ordinal = report;
                // Each finite block opens a new stream with its own sample origin.
                segment.start_sample = None;
                segments.push(segment);
            }
            Ok(segments)
        })
    }

    pub(crate) fn store_rolling_segment(
        &self,
        session_id: u128,
        output: &Path,
        ordinal: u64,
        plan: &ScanPlan,
    ) -> Result<Segment> {
        self.commit(
            Key {
                session_id,
                ordinal,
                segment: true,
            },
            |sink| records::rolling(output, ordinal, ordinal, plan, sink),
        )
    }
}
