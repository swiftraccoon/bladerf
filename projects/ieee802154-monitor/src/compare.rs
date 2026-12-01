//! Bounded exact-identity comparison for hard- and soft-decoder candidate archives.
//!
//! The comparison is deliberately narrower than over-air deduplication. Two
//! candidates overlap only when their recovered-chip completion position and
//! complete PSDU bytes are identical. The archive header binds both inputs to
//! the same IEEE 802.15.4 channel and rates before records are compared.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(super) use crate::archive::Limits;
use crate::archive::{
    ArchiveReader, CHANNEL_SAMPLE_RATE_HZ, FILE_HEADER_LEN, FcsStatus, IO_BUFFER_BYTES,
    MAX_INPUT_BYTES, MAX_RECORDS, RECOVERED_CHIP_RATE_HZ, checked_add,
};
#[cfg(test)]
use crate::archive::{FILE_MAGIC, RECORD_HEADER_LEN, RECORD_MAGIC, VERSION};
use anyhow::{Context, Result, ensure};
use serde::Serialize;

const MAX_SUMMARY_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) hard_input: PathBuf,
    pub(crate) soft_input: PathBuf,
    pub(crate) output: PathBuf,
    pub(crate) limits: Limits,
}

#[derive(Debug, Serialize)]
pub(crate) struct Summary {
    schema_version: u32,
    operation: &'static str,
    hard_source_format: &'static str,
    hard_source_bytes: u64,
    hard_source_sha256: String,
    soft_source_format: &'static str,
    soft_source_bytes: u64,
    soft_source_sha256: String,
    ieee802154_channel: u8,
    channel_sample_rate_hz: u32,
    recovered_chip_rate_hz: u32,
    hard_candidate_record_count: u64,
    soft_candidate_record_count: u64,
    hard_valid_fcs_record_count: u64,
    soft_valid_fcs_record_count: u64,
    exact_identity_overlap_record_count: u64,
    hard_only_record_count: u64,
    soft_only_record_count: u64,
    identity_union_record_count: u64,
    exact_identity_overlap_valid_fcs_record_count: u64,
    hard_only_valid_fcs_record_count: u64,
    soft_only_valid_fcs_record_count: u64,
    identity_union_valid_fcs_record_count: u64,
    configured_max_input_bytes: u64,
    configured_max_records: u64,
}

#[derive(Debug, Default, Eq, PartialEq)]
struct Partitions {
    overlap: u64,
    hard_only: u64,
    soft_only: u64,
    overlap_valid: u64,
    hard_only_valid: u64,
    soft_only_valid: u64,
}

impl Partitions {
    fn add_overlap(&mut self, valid: bool) -> Result<()> {
        self.overlap = checked_add(self.overlap, 1, "overlap records")?;
        if valid {
            self.overlap_valid = checked_add(self.overlap_valid, 1, "valid overlap records")?;
        }
        Ok(())
    }

    fn add_hard_only(&mut self, valid: bool) -> Result<()> {
        self.hard_only = checked_add(self.hard_only, 1, "hard-only records")?;
        if valid {
            self.hard_only_valid = checked_add(self.hard_only_valid, 1, "valid hard-only records")?;
        }
        Ok(())
    }

    fn add_soft_only(&mut self, valid: bool) -> Result<()> {
        self.soft_only = checked_add(self.soft_only, 1, "soft-only records")?;
        if valid {
            self.soft_only_valid = checked_add(self.soft_only_valid, 1, "valid soft-only records")?;
        }
        Ok(())
    }
}

fn compare_readers(hard: &mut ArchiveReader, soft: &mut ArchiveReader) -> Result<Partitions> {
    let mut partitions = Partitions::default();
    let mut hard_candidate = hard.next_candidate()?;
    let mut soft_candidate = soft.next_candidate()?;
    while hard_candidate.is_some() || soft_candidate.is_some() {
        match (&hard_candidate, &soft_candidate) {
            (Some(hard_value), Some(soft_value)) => {
                match hard_value.chip_count.cmp(&soft_value.chip_count) {
                    std::cmp::Ordering::Less => {
                        partitions.add_hard_only(hard_value.status == FcsStatus::Valid)?;
                        hard_candidate = hard.next_candidate()?;
                    }
                    std::cmp::Ordering::Greater => {
                        partitions.add_soft_only(soft_value.status == FcsStatus::Valid)?;
                        soft_candidate = soft.next_candidate()?;
                    }
                    std::cmp::Ordering::Equal => {
                        if hard_value.psdu() == soft_value.psdu() {
                            ensure!(
                                hard_value.status == soft_value.status,
                                "identical candidates have inconsistent FCS classification"
                            );
                            partitions.add_overlap(hard_value.status == FcsStatus::Valid)?;
                        } else {
                            partitions.add_hard_only(hard_value.status == FcsStatus::Valid)?;
                            partitions.add_soft_only(soft_value.status == FcsStatus::Valid)?;
                        }
                        hard_candidate = hard.next_candidate()?;
                        soft_candidate = soft.next_candidate()?;
                    }
                }
            }
            (Some(hard_value), None) => {
                partitions.add_hard_only(hard_value.status == FcsStatus::Valid)?;
                hard_candidate = hard.next_candidate()?;
            }
            (None, Some(soft_value)) => {
                partitions.add_soft_only(soft_value.status == FcsStatus::Valid)?;
                soft_candidate = soft.next_candidate()?;
            }
            (None, None) => break,
        }
    }
    Ok(partitions)
}

fn new_output_directory(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent().filter(|value| !value.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("create output parent {}", parent.display()))?;
    }
    DirBuilder::new().mode(0o700).create(path).with_context(|| {
        format!(
            "create new output directory {} (existing outputs are preserved)",
            path.display()
        )
    })
}

fn write_summary(output: &Path, summary: &Summary) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(summary)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() <= MAX_SUMMARY_BYTES,
        "comparison summary exceeds the fixed {MAX_SUMMARY_BYTES}-byte limit"
    );
    let partial = output.join("summary.json.partial");
    let final_path = output.join("summary.json");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .with_context(|| format!("create {}", partial.display()))?;
    let mut writer = BufWriter::with_capacity(IO_BUFFER_BYTES, file);
    writer.write_all(&bytes)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    fs::hard_link(&partial, &final_path).with_context(|| {
        format!(
            "publish {} without replacing an existing output",
            final_path.display()
        )
    })?;
    fs::remove_file(&partial)?;
    File::open(output)?.sync_all()?;
    Ok(())
}

pub(crate) fn run(request: Request) -> Result<Summary> {
    ensure!(
        (FILE_HEADER_LEN as u64..=MAX_INPUT_BYTES).contains(&request.limits.max_input_bytes),
        "candidate input byte limit must be {FILE_HEADER_LEN}..={MAX_INPUT_BYTES} per lane"
    );
    ensure!(
        (1..=MAX_RECORDS).contains(&request.limits.max_records),
        "candidate record limit must be 1..={MAX_RECORDS} per lane"
    );
    let mut hard = ArchiveReader::open(&request.hard_input, request.limits)?;
    let mut soft = ArchiveReader::open(&request.soft_input, request.limits)?;
    ensure!(
        hard.header == soft.header,
        "hard and soft archives must have the same channel and rate contract"
    );
    let channel = hard.header.channel;
    let partitions = compare_readers(&mut hard, &mut soft)?;
    let hard_report = hard.finish()?;
    let soft_report = soft.finish()?;

    ensure!(
        checked_add(partitions.overlap, partitions.hard_only, "hard partition")?
            == hard_report.counts.records,
        "hard comparison partition does not match its archive"
    );
    ensure!(
        checked_add(partitions.overlap, partitions.soft_only, "soft partition")?
            == soft_report.counts.records,
        "soft comparison partition does not match its archive"
    );
    ensure!(
        checked_add(
            partitions.overlap_valid,
            partitions.hard_only_valid,
            "valid hard partition",
        )? == hard_report.counts.valid,
        "valid hard comparison partition does not match its archive"
    );
    ensure!(
        checked_add(
            partitions.overlap_valid,
            partitions.soft_only_valid,
            "valid soft partition",
        )? == soft_report.counts.valid,
        "valid soft comparison partition does not match its archive"
    );
    let identity_union_record_count = checked_add(
        checked_add(partitions.overlap, partitions.hard_only, "identity union")?,
        partitions.soft_only,
        "identity union",
    )?;
    let identity_union_valid_fcs_record_count = checked_add(
        checked_add(
            partitions.overlap_valid,
            partitions.hard_only_valid,
            "valid identity union",
        )?,
        partitions.soft_only_valid,
        "valid identity union",
    )?;
    let summary = Summary {
        schema_version: 1,
        operation: "compare_ieee802154_candidate_lanes",
        hard_source_format: "ieee802154_raw_candidates_v1",
        hard_source_bytes: hard_report.bytes,
        hard_source_sha256: hard_report.sha256,
        soft_source_format: "ieee802154_raw_candidates_v1",
        soft_source_bytes: soft_report.bytes,
        soft_source_sha256: soft_report.sha256,
        ieee802154_channel: channel,
        channel_sample_rate_hz: CHANNEL_SAMPLE_RATE_HZ,
        recovered_chip_rate_hz: RECOVERED_CHIP_RATE_HZ,
        hard_candidate_record_count: hard_report.counts.records,
        soft_candidate_record_count: soft_report.counts.records,
        hard_valid_fcs_record_count: hard_report.counts.valid,
        soft_valid_fcs_record_count: soft_report.counts.valid,
        exact_identity_overlap_record_count: partitions.overlap,
        hard_only_record_count: partitions.hard_only,
        soft_only_record_count: partitions.soft_only,
        identity_union_record_count,
        exact_identity_overlap_valid_fcs_record_count: partitions.overlap_valid,
        hard_only_valid_fcs_record_count: partitions.hard_only_valid,
        soft_only_valid_fcs_record_count: partitions.soft_only_valid,
        identity_union_valid_fcs_record_count,
        configured_max_input_bytes: request.limits.max_input_bytes,
        configured_max_records: request.limits.max_records,
    };
    new_output_directory(&request.output)?;
    write_summary(&request.output, &summary)?;
    crate::print_summary(&summary, "Candidate comparison output", &request.output)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn archive_header(channel: u8) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(FILE_HEADER_LEN);
        bytes.extend_from_slice(FILE_MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&(FILE_HEADER_LEN as u16).to_le_bytes());
        bytes.push(channel);
        bytes.push(0);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&CHANNEL_SAMPLE_RATE_HZ.to_le_bytes());
        bytes.extend_from_slice(&RECOVERED_CHIP_RATE_HZ.to_le_bytes());
        bytes
    }

    fn append_record(bytes: &mut Vec<u8>, chip_count: u64, psdu: &[u8]) {
        bytes.extend_from_slice(RECORD_MAGIC);
        bytes.extend_from_slice(&((RECORD_HEADER_LEN + psdu.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&chip_count.to_le_bytes());
        bytes.extend_from_slice(&(psdu.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(psdu);
    }

    fn ack() -> Vec<u8> {
        vec![0x02, 0x00, 0x53, 0xa6, 0xd5]
    }

    fn invalid_ack() -> Vec<u8> {
        let mut bytes = ack();
        bytes[4] ^= 1;
        bytes
    }

    fn compare_bytes(hard: &[u8], soft: &[u8], max_records: u64) -> (Summary, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let hard_input = directory.path().join("hard.i154raw");
        let soft_input = directory.path().join("soft.i154raw");
        fs::write(&hard_input, hard).unwrap();
        fs::write(&soft_input, soft).unwrap();
        let summary = run(Request {
            hard_input,
            soft_input,
            output: directory.path().join("out"),
            limits: Limits {
                max_input_bytes: 1024 * 1024,
                max_records,
            },
        })
        .unwrap();
        (summary, directory)
    }

    #[test]
    fn empty_and_identical_archives_have_exact_partitions() {
        let empty = archive_header(17);
        let (summary, _) = compare_bytes(&empty, &empty, 1);
        assert_eq!(summary.hard_candidate_record_count, 0);
        assert_eq!(summary.soft_candidate_record_count, 0);
        assert_eq!(summary.identity_union_record_count, 0);

        let mut identical = archive_header(17);
        append_record(&mut identical, 704, &ack());
        let (summary, directory) = compare_bytes(&identical, &identical, 1);
        assert_eq!(summary.hard_candidate_record_count, 1);
        assert_eq!(summary.soft_candidate_record_count, 1);
        assert_eq!(summary.hard_valid_fcs_record_count, 1);
        assert_eq!(summary.soft_valid_fcs_record_count, 1);
        assert_eq!(summary.exact_identity_overlap_record_count, 1);
        assert_eq!(summary.exact_identity_overlap_valid_fcs_record_count, 1);
        assert_eq!(summary.hard_only_record_count, 0);
        assert_eq!(summary.soft_only_record_count, 0);
        assert_eq!(summary.identity_union_record_count, 1);
        let serialized: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.path().join("out/summary.json")).unwrap())
                .unwrap();
        assert_eq!(serialized["schema_version"], 1);
        assert_eq!(
            serialized["operation"],
            "compare_ieee802154_candidate_lanes"
        );
        let mut fields = serialized
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "channel_sample_rate_hz",
                "configured_max_input_bytes",
                "configured_max_records",
                "exact_identity_overlap_record_count",
                "exact_identity_overlap_valid_fcs_record_count",
                "hard_candidate_record_count",
                "hard_only_record_count",
                "hard_only_valid_fcs_record_count",
                "hard_source_bytes",
                "hard_source_format",
                "hard_source_sha256",
                "hard_valid_fcs_record_count",
                "identity_union_record_count",
                "identity_union_valid_fcs_record_count",
                "ieee802154_channel",
                "operation",
                "recovered_chip_rate_hz",
                "schema_version",
                "soft_candidate_record_count",
                "soft_only_record_count",
                "soft_only_valid_fcs_record_count",
                "soft_source_bytes",
                "soft_source_format",
                "soft_source_sha256",
                "soft_valid_fcs_record_count",
            ]
        );
        let serialized_text = serde_json::to_string(&serialized).unwrap();
        assert!(!serialized_text.contains("psdu"));
        assert!(!serialized_text.contains("recovered_chip_count_at_end"));
        assert!(!serialized_text.contains("source_file"));
    }

    #[test]
    fn exact_identity_requires_both_position_and_psdu() {
        let mut hard = archive_header(17);
        append_record(&mut hard, 100, &ack());
        append_record(&mut hard, 300, &invalid_ack());
        let mut soft = archive_header(17);
        append_record(&mut soft, 100, &invalid_ack());
        append_record(&mut soft, 200, &ack());
        let (summary, _) = compare_bytes(&hard, &soft, 2);
        assert_eq!(summary.exact_identity_overlap_record_count, 0);
        assert_eq!(summary.hard_only_record_count, 2);
        assert_eq!(summary.soft_only_record_count, 2);
        assert_eq!(summary.identity_union_record_count, 4);
        assert_eq!(summary.hard_only_valid_fcs_record_count, 1);
        assert_eq!(summary.soft_only_valid_fcs_record_count, 1);
        assert_eq!(summary.identity_union_valid_fcs_record_count, 2);
    }

    #[test]
    fn valid_invalid_and_length_invalid_records_partition_independently() {
        let mut hard = archive_header(18);
        append_record(&mut hard, 10, &ack());
        append_record(&mut hard, 20, &invalid_ack());
        append_record(&mut hard, 30, &[0x00]);
        let mut soft = archive_header(18);
        append_record(&mut soft, 10, &ack());
        append_record(&mut soft, 40, &ack());
        let (summary, _) = compare_bytes(&hard, &soft, 3);
        assert_eq!(summary.hard_candidate_record_count, 3);
        assert_eq!(summary.soft_candidate_record_count, 2);
        assert_eq!(summary.hard_valid_fcs_record_count, 1);
        assert_eq!(summary.soft_valid_fcs_record_count, 2);
        assert_eq!(summary.exact_identity_overlap_record_count, 1);
        assert_eq!(summary.hard_only_record_count, 2);
        assert_eq!(summary.soft_only_record_count, 1);
        assert_eq!(summary.exact_identity_overlap_valid_fcs_record_count, 1);
        assert_eq!(summary.hard_only_valid_fcs_record_count, 0);
        assert_eq!(summary.soft_only_valid_fcs_record_count, 1);
        assert_eq!(summary.identity_union_valid_fcs_record_count, 2);
    }

    #[test]
    fn swapping_lane_roles_only_swaps_role_bound_fields() {
        let mut hard = archive_header(16);
        append_record(&mut hard, 10, &ack());
        let mut soft = archive_header(16);
        append_record(&mut soft, 20, &invalid_ack());
        let (forward, _) = compare_bytes(&hard, &soft, 1);
        let (reverse, _) = compare_bytes(&soft, &hard, 1);
        assert_eq!(
            forward.hard_only_record_count,
            reverse.soft_only_record_count
        );
        assert_eq!(
            forward.soft_only_record_count,
            reverse.hard_only_record_count
        );
        assert_eq!(
            forward.identity_union_record_count,
            reverse.identity_union_record_count
        );
        assert_eq!(forward.hard_source_sha256, reverse.soft_source_sha256);
        assert_eq!(forward.soft_source_sha256, reverse.hard_source_sha256);
    }

    #[test]
    fn rejects_malformed_mismatched_symlinked_and_over_limit_inputs() {
        let directory = tempfile::tempdir().unwrap();
        let hard = directory.path().join("hard.i154raw");
        let soft = directory.path().join("soft.i154raw");
        fs::write(&hard, archive_header(16)).unwrap();
        fs::write(&soft, archive_header(17)).unwrap();
        let request = |hard_input: PathBuf, soft_input: PathBuf, output: &str, records| Request {
            hard_input,
            soft_input,
            output: directory.path().join(output),
            limits: Limits {
                max_input_bytes: 1024,
                max_records: records,
            },
        };
        assert!(run(request(hard.clone(), soft.clone(), "mismatch", 1)).is_err());

        fs::write(&soft, archive_header(16)).unwrap();
        let alias = directory.path().join("alias.i154raw");
        symlink(&hard, &alias).unwrap();
        assert!(run(request(alias, soft.clone(), "symlink", 1)).is_err());

        let mut nonmonotonic = archive_header(16);
        append_record(&mut nonmonotonic, 2, &ack());
        append_record(&mut nonmonotonic, 2, &ack());
        fs::write(&hard, nonmonotonic).unwrap();
        assert!(run(request(hard.clone(), soft.clone(), "nonmonotonic", 2)).is_err());

        let mut two = archive_header(16);
        append_record(&mut two, 1, &ack());
        append_record(&mut two, 2, &ack());
        fs::write(&hard, two).unwrap();
        assert!(run(request(hard.clone(), soft.clone(), "record-limit", 1)).is_err());

        fs::write(&hard, archive_header(16)).unwrap();
        let mut too_small = request(hard, soft, "byte-limit", 1);
        too_small.limits.max_input_bytes = (FILE_HEADER_LEN - 1) as u64;
        assert!(run(too_small).is_err());
        assert!(Limits::from_cli(0, 1).is_err());
        assert!(Limits::from_cli(8193, 1).is_err());
        assert!(Limits::from_cli(1, 0).is_err());
        assert!(Limits::from_cli(1, MAX_RECORDS + 1).is_err());
        assert!(checked_add(u64::MAX, 1, "test").is_err());
    }

    #[test]
    fn rejects_path_replacement_after_the_archive_was_read() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("input.i154raw");
        let replacement = directory.path().join("replacement.i154raw");
        fs::write(&input, archive_header(17)).unwrap();
        let limits = Limits {
            max_input_bytes: 1024,
            max_records: 1,
        };
        let mut reader = ArchiveReader::open(&input, limits).unwrap();
        assert!(reader.next_candidate().unwrap().is_none());
        fs::write(&replacement, archive_header(17)).unwrap();
        fs::rename(&replacement, &input).unwrap();
        assert!(reader.finish().is_err());
    }

    #[test]
    fn publishes_private_summary_without_overwrite() {
        let archive = archive_header(17);
        let (summary, directory) = compare_bytes(&archive, &archive, 1);
        let output = directory.path().join("out");
        assert_eq!(summary.identity_union_record_count, 0);
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(output.join("summary.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(!output.join("summary.json.partial").exists());
        let before = fs::read(output.join("summary.json")).unwrap();
        assert!(
            run(Request {
                hard_input: directory.path().join("hard.i154raw"),
                soft_input: directory.path().join("soft.i154raw"),
                output: output.clone(),
                limits: Limits {
                    max_input_bytes: 1024,
                    max_records: 1,
                },
            })
            .is_err()
        );
        assert_eq!(fs::read(output.join("summary.json")).unwrap(), before);
    }
}
