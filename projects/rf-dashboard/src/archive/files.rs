//! Directory transactions, private files and oldest-first retention.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;

use super::{Archive, ArchiveEntry, WhenFull, records::Sink, staging::Staging};

pub(super) struct Key {
    pub(super) session_id: u128,
    pub(super) ordinal: u64,
    pub(super) segment: bool,
}

impl Key {
    pub(super) fn name(&self) -> String {
        let kind = if self.segment { 'r' } else { 'v' };
        format!(
            "{:039}-{:020}-{kind}.jsonl.gz",
            self.session_id, self.ordinal
        )
    }

    pub(super) fn parse(name: &str) -> Option<Self> {
        let suffix = name.strip_suffix(".jsonl.gz")?;
        let mut parts = suffix.split('-');
        let session_id = parts.next()?.parse().ok()?;
        let ordinal = parts.next()?.parse().ok()?;
        let segment = match parts.next()? {
            "r" => true,
            "v" => false,
            _ => return None,
        };
        let key = Self {
            session_id,
            ordinal,
            segment,
        };
        (key.name() == name).then_some(key)
    }
}

pub(super) fn entries(directory: &Path) -> io::Result<Vec<ArchiveEntry>> {
    let mut chunks = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(key) = Key::parse(&name) {
            if !entry.file_type()?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid archive chunk",
                ));
            }
            let metadata = entry.metadata()?;
            chunks.push(ArchiveEntry {
                name,
                bytes: metadata.len(),
                allocated_bytes: metadata.blocks() * 512,
                session_id: key.session_id,
                ordinal: key.ordinal,
                segment: key.segment,
            });
        }
    }
    chunks.sort_unstable_by(|a, b| b.name.cmp(&a.name));
    Ok(chunks)
}

pub(super) fn open(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive chunk must be a regular file",
        ));
    }
    Ok(file)
}

impl Archive {
    pub(super) fn commit<T>(
        &self,
        key: Key,
        records: impl FnOnce(&mut Sink<'_>) -> Result<T>,
    ) -> Result<T> {
        // An independent dashboard process or concurrent HTTP reader uses the same
        // directory inode. The pending file has a fixed name so crashes cannot
        // accumulate orphan staging files.
        let directory = File::open(&self.directory)?;
        directory.lock()?;
        let pending = self.directory.join(".pending");
        remove_pending(&pending)?;
        let result = self.stage(&directory, &pending, &key, records);
        if let Err(error) = remove_pending(&pending) {
            return Err(error).context("remove decoded archive staging file");
        }
        result
    }

    fn stage<T>(
        &self,
        directory: &File,
        pending: &Path,
        key: &Key,
        records: impl FnOnce(&mut Sink<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut staging = Staging::new(pending, self.staging_bytes.min(self.committed_bytes));
        let result = records(&mut Sink::new(&mut staging, key))?;
        let target = self.directory.join(key.name());
        let Some(output) = staging.finish()? else {
            ensure!(
                !target.try_exists()?,
                "empty retry would replace decoded data"
            );
            return Ok(result);
        };
        output.sync_all()?;
        let exists = target.try_exists()?;
        if exists {
            ensure!(
                same_records(pending, &target)?,
                "conflicting decoded archive retry"
            );
            if matches!(self.when_full, WhenFull::Stop) {
                directory.sync_all()?;
                return Ok(result);
            }
        }
        let name = key.name();
        let mut previous = entries(&self.directory)?;
        previous.retain(|entry| entry.name != name);
        let stored = if exists {
            open(&target)?.metadata()?
        } else {
            output.metadata()?
        };
        let allocated = stored.blocks() * 512;
        ensure!(
            allocated <= self.committed_bytes,
            "decoded visit exceeds archive budget"
        );
        let mut used = previous
            .iter()
            .try_fold(allocated, |bytes, entry| {
                bytes.checked_add(entry.allocated_bytes)
            })
            .context("decoded archive size overflow")?;
        if matches!(self.when_full, WhenFull::Stop) {
            ensure!(
                used <= self.committed_bytes && previous.len() < self.max_chunks,
                "decoded archive is full; export and remove older files, increase --archive-mib, or select --when-full rotate"
            );
        }
        if !exists {
            fs::hard_link(pending, &target)?;
        }
        // Protect the incoming batch, including late arrivals. Reclaim by capture
        // order among the other chunks only after this name is durable. Repeating a
        // transaction after interruption completes any outstanding rotation.
        directory.sync_all()?;
        while used > self.committed_bytes || previous.len() >= self.max_chunks {
            let oldest = previous
                .pop()
                .context("archive retention accounting mismatch")?;
            fs::remove_file(self.directory.join(oldest.name))?;
            used -= oldest.allocated_bytes;
        }
        directory.sync_all()?;
        Ok(result)
    }
}

fn remove_pending(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Compare observations across encoder settings and versions when an interrupted visit retries.
fn same_records(first: &Path, second: &Path) -> io::Result<bool> {
    let mut first = BufReader::new(MultiGzDecoder::new(open(first)?));
    let mut second = BufReader::new(MultiGzDecoder::new(open(second)?));
    loop {
        let a = first.fill_buf()?;
        let b = second.fill_buf()?;
        let overlap = a.len().min(b.len());
        if overlap == 0 {
            return Ok(a.is_empty() && b.is_empty());
        }
        if a[..overlap] != b[..overlap] {
            return Ok(false);
        }
        first.consume(overlap);
        second.consume(overlap);
    }
}
