//! Checked streaming reader for the I154RAW candidate archive.
//!
//! Each record is bound to the source digest before classification. Finishing
//! checks both the original descriptor and the named file before publishing.

use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(super) const FILE_MAGIC: &[u8; 8] = b"I154RAW\0";
pub(super) const RECORD_MAGIC: &[u8; 4] = b"PSDU";
pub(super) const VERSION: u16 = 1;
pub(super) const FILE_HEADER_LEN: usize = 24;
pub(super) const RECORD_HEADER_LEN: usize = 20;
pub(super) const CHANNEL_SAMPLE_RATE_HZ: u32 = 4_000_000;
pub(super) const RECOVERED_CHIP_RATE_HZ: u32 = 2_000_000;
pub(super) const MAX_PSDU_BYTES: usize = 127;
pub(super) const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub(super) const MAX_RECORDS: u64 = 10_000_000;
pub(super) const IO_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(super) max_input_bytes: u64,
    pub(super) max_records: u64,
}

impl Limits {
    pub(crate) fn from_cli(max_input_mib: u32, max_records: u64) -> Result<Self> {
        ensure!(
            (1..=8192).contains(&max_input_mib),
            "candidate input limit must be 1..=8192 MiB per source"
        );
        ensure!(
            (1..=MAX_RECORDS).contains(&max_records),
            "candidate record limit must be 1..={MAX_RECORDS} per source"
        );
        Ok(Self {
            max_input_bytes: u64::from(max_input_mib) * 1024 * 1024,
            max_records,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ArchiveHeader {
    pub(super) channel: u8,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum FcsStatus {
    LengthInvalid,
    Valid,
    Invalid,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Counts {
    pub(super) records: u64,
    pub(super) valid: u64,
    pub(super) invalid: u64,
    pub(super) invalid_length: u64,
}

impl Counts {
    pub(super) fn add_status(&mut self, status: FcsStatus) -> Result<()> {
        self.records = checked_add(self.records, 1, "record")?;
        match status {
            FcsStatus::Valid => self.valid = checked_add(self.valid, 1, "valid-FCS record")?,
            FcsStatus::Invalid => {
                self.invalid = checked_add(self.invalid, 1, "invalid-FCS record")?;
            }
            FcsStatus::LengthInvalid => {
                self.invalid_length = checked_add(self.invalid_length, 1, "invalid-length record")?;
            }
        }
        Ok(())
    }

    pub(super) fn checked_add(self, other: Self, what: &'static str) -> Result<Self> {
        Ok(Self {
            records: checked_add(self.records, other.records, what)?,
            valid: checked_add(self.valid, other.valid, what)?,
            invalid: checked_add(self.invalid, other.invalid, what)?,
            invalid_length: checked_add(self.invalid_length, other.invalid_length, what)?,
        })
    }

    pub(super) fn checked_sub(self, other: Self, what: &'static str) -> Result<Self> {
        Ok(Self {
            records: self
                .records
                .checked_sub(other.records)
                .with_context(|| format!("{what} record count underflow"))?,
            valid: self
                .valid
                .checked_sub(other.valid)
                .with_context(|| format!("{what} valid count underflow"))?,
            invalid: self
                .invalid
                .checked_sub(other.invalid)
                .with_context(|| format!("{what} invalid count underflow"))?,
            invalid_length: self
                .invalid_length
                .checked_sub(other.invalid_length)
                .with_context(|| format!("{what} invalid-length count underflow"))?,
        })
    }

    pub(super) fn ensure_closed(self, what: &'static str) -> Result<()> {
        ensure!(
            checked_add(
                checked_add(self.valid, self.invalid, what)?,
                self.invalid_length,
                what,
            )? == self.records,
            "{what} FCS partition does not close"
        );
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Candidate {
    pub(super) index: u64,
    pub(super) chip_count: u64,
    pub(super) psdu: [u8; MAX_PSDU_BYTES],
    pub(super) psdu_length: usize,
    pub(super) status: FcsStatus,
    pub(super) received_fcs: Option<u16>,
    pub(super) computed_fcs: Option<u16>,
}

impl Candidate {
    pub(super) fn psdu(&self) -> &[u8] {
        &self.psdu[..self.psdu_length]
    }
}

#[derive(Clone, Debug)]
struct Snapshot {
    bytes: u64,
    modified: SystemTime,
    device: u64,
    inode: u64,
}

#[derive(Debug)]
pub(super) struct SourceReport {
    pub(super) bytes: u64,
    pub(super) sha256: String,
    pub(super) counts: Counts,
}

#[derive(Debug)]
pub(super) struct ArchiveReader {
    path: PathBuf,
    reader: BufReader<File>,
    before: Snapshot,
    digest: Sha256,
    pub(super) header: ArchiveHeader,
    consumed: u64,
    counts: Counts,
    last_chip_count: Option<u64>,
    max_records: u64,
}

impl ArchiveReader {
    pub(super) fn file_identity(&self) -> (u64, u64) {
        (self.before.device, self.before.inode)
    }

    pub(super) fn open(path: &Path, limits: Limits) -> Result<Self> {
        let path_metadata = fs::symlink_metadata(path)
            .with_context(|| format!("inspect candidate archive path {}", path.display()))?;
        ensure!(
            path_metadata.file_type().is_file(),
            "candidate archive must be a direct regular file"
        );
        let file = File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .with_context(|| format!("open candidate archive {}", path.display()))?,
        );
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file(),
            "candidate archive must be a regular file"
        );
        ensure!(
            metadata.dev() == path_metadata.dev() && metadata.ino() == path_metadata.ino(),
            "candidate archive path changed while opening"
        );
        ensure!(
            (FILE_HEADER_LEN as u64..=limits.max_input_bytes).contains(&metadata.len()),
            "candidate archive byte length is outside the configured per-source limit"
        );
        let before = Snapshot {
            bytes: metadata.len(),
            modified: metadata
                .modified()
                .context("read candidate archive modification time")?,
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        let mut reader = BufReader::with_capacity(IO_BUFFER_BYTES, file);
        let mut digest = Sha256::new();
        let mut bytes = [0u8; FILE_HEADER_LEN];
        read_exact_hashed(
            &mut reader,
            &mut bytes,
            &mut digest,
            "read candidate archive header",
        )?;
        let header = parse_file_header(&bytes)?;
        Ok(Self {
            path: path.to_path_buf(),
            reader,
            before,
            digest,
            header,
            consumed: FILE_HEADER_LEN as u64,
            counts: Counts::default(),
            last_chip_count: None,
            max_records: limits.max_records,
        })
    }

    pub(super) fn next_candidate(&mut self) -> Result<Option<Candidate>> {
        if self.consumed == self.before.bytes {
            return Ok(None);
        }
        ensure!(
            self.before.bytes - self.consumed >= RECORD_HEADER_LEN as u64,
            "truncated candidate record header"
        );
        ensure!(
            self.counts.records < self.max_records,
            "candidate record limit exceeded"
        );
        let mut header = [0u8; RECORD_HEADER_LEN];
        read_exact_hashed(
            &mut self.reader,
            &mut header,
            &mut self.digest,
            "read candidate record header",
        )?;
        self.consumed = checked_add(self.consumed, RECORD_HEADER_LEN as u64, "input bytes")?;
        ensure!(
            &header[..4] == RECORD_MAGIC,
            "invalid candidate record magic"
        );
        let record_length = u64::from(u32_le(&header, 4));
        let chip_count = u64_le(&header, 8);
        ensure!(
            chip_count > 0,
            "candidate recovered chip count must be positive"
        );
        ensure!(
            self.last_chip_count.is_none_or(|prior| chip_count > prior),
            "candidate recovered chip counts must be strictly increasing"
        );
        let psdu_length = usize::from(u16_le(&header, 16));
        ensure!(
            (1..=MAX_PSDU_BYTES).contains(&psdu_length),
            "candidate PSDU length must be 1..={MAX_PSDU_BYTES}"
        );
        ensure!(u16_le(&header, 18) == 0, "unknown candidate record flags");
        ensure!(
            record_length == (RECORD_HEADER_LEN + psdu_length) as u64,
            "candidate record length does not match PSDU length"
        );
        ensure!(
            u64::try_from(psdu_length)? <= self.before.bytes - self.consumed,
            "truncated candidate PSDU"
        );
        let mut psdu = [0u8; MAX_PSDU_BYTES];
        read_exact_hashed(
            &mut self.reader,
            &mut psdu[..psdu_length],
            &mut self.digest,
            "read candidate PSDU",
        )?;
        self.consumed = checked_add(self.consumed, u64::try_from(psdu_length)?, "input bytes")?;
        let (status, received_fcs, computed_fcs) = classify_fcs(&psdu[..psdu_length]);
        let index = self.counts.records;
        self.counts.add_status(status)?;
        self.last_chip_count = Some(chip_count);
        Ok(Some(Candidate {
            index,
            chip_count,
            psdu,
            psdu_length,
            status,
            received_fcs,
            computed_fcs,
        }))
    }

    pub(super) fn finish(mut self) -> Result<SourceReport> {
        ensure!(
            self.consumed == self.before.bytes,
            "candidate archive length changed while reading"
        );
        let mut trailing = [0u8; 1];
        ensure!(
            self.reader.read(&mut trailing)? == 0,
            "candidate archive grew while reading"
        );
        let metadata = self.reader.get_ref().metadata()?;
        let path_metadata = fs::symlink_metadata(&self.path)
            .context("reinspect candidate archive path after comparison")?;
        ensure!(
            path_metadata.file_type().is_file(),
            "candidate archive path is no longer a direct regular file"
        );
        ensure!(
            metadata.len() == self.before.bytes
                && metadata.modified()? == self.before.modified
                && metadata.dev() == self.before.device
                && metadata.ino() == self.before.inode
                && path_metadata.dev() == self.before.device
                && path_metadata.ino() == self.before.inode,
            "candidate archive changed while reading"
        );
        self.counts.ensure_closed("source")?;
        Ok(SourceReport {
            bytes: self.before.bytes,
            sha256: format!("{:x}", self.digest.finalize()),
            counts: self.counts,
        })
    }
}

pub(super) fn checked_add(left: u64, right: u64, what: &'static str) -> Result<u64> {
    left.checked_add(right)
        .with_context(|| format!("{what} count overflow"))
}

pub(super) fn u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("fixed header"))
}

pub(super) fn u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("fixed header"))
}

pub(super) fn u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("fixed header"))
}

fn read_exact_hashed(
    reader: &mut impl Read,
    bytes: &mut [u8],
    digest: &mut Sha256,
    context: &'static str,
) -> Result<()> {
    reader.read_exact(bytes).context(context)?;
    digest.update(bytes);
    Ok(())
}

fn parse_file_header(bytes: &[u8; FILE_HEADER_LEN]) -> Result<ArchiveHeader> {
    ensure!(&bytes[..8] == FILE_MAGIC, "invalid candidate archive magic");
    ensure!(
        u16_le(bytes, 8) == VERSION,
        "unsupported candidate archive version"
    );
    ensure!(
        usize::from(u16_le(bytes, 10)) == FILE_HEADER_LEN,
        "unsupported candidate archive header length"
    );
    let channel = bytes[12];
    ensure!(
        (11..=26).contains(&channel),
        "candidate archive channel must be 11..=26"
    );
    ensure!(bytes[13] == 0, "unknown candidate archive flags");
    ensure!(
        u16_le(bytes, 14) == 0,
        "candidate archive reserved field is nonzero"
    );
    ensure!(
        u32_le(bytes, 16) == CHANNEL_SAMPLE_RATE_HZ,
        "candidate archive channel sample rate must be {CHANNEL_SAMPLE_RATE_HZ} Hz"
    );
    ensure!(
        u32_le(bytes, 20) == RECOVERED_CHIP_RATE_HZ,
        "candidate archive recovered chip rate must be {RECOVERED_CHIP_RATE_HZ} chips/s"
    );
    Ok(ArchiveHeader { channel })
}

pub(super) fn dot15d4_fcs(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for byte in bytes {
        crc ^= u16::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
        }
    }
    crc
}

pub(super) fn classify_fcs(psdu: &[u8]) -> (FcsStatus, Option<u16>, Option<u16>) {
    if psdu.len() < 2 {
        return (FcsStatus::LengthInvalid, None, None);
    }
    let payload_end = psdu.len() - 2;
    let received = u16::from_le_bytes([psdu[payload_end], psdu[payload_end + 1]]);
    let computed = dot15d4_fcs(&psdu[..payload_end]);
    let status = if received == computed {
        FcsStatus::Valid
    } else {
        FcsStatus::Invalid
    };
    (status, Some(received), Some(computed))
}
