//! Admit bounded report and state files and atomically publish durable inventory updates.

use super::{
    InventoryFile, LoadedReport, MAX_CONFIGURATION_HISTORY, MAX_INVENTORY_CELLS, MAX_REPORT_BYTES,
    MAX_SOURCE_REPORTS, MAX_STATE_BYTES, Rat, SCHEMA_VERSION, STATE_OPERATION, sha256_hex,
    system_time_unix_ms,
};
use crate::file_pin;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

pub(super) fn load_report(path: &Path, observed_override: Option<i64>) -> Result<LoadedReport> {
    let (input, length) = file_pin::open_regular(path, MAX_REPORT_BYTES)
        .with_context(|| format!("open cellular report {}", path.display()))?;
    let modified = input
        .metadata()
        .and_then(|metadata| metadata.modified())
        .context("read cellular report modification time")?;
    let mut bytes = Vec::with_capacity(usize::try_from(length).unwrap_or(usize::MAX));
    input
        .take(length + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read cellular report {}", path.display()))?;
    ensure!(
        bytes.len() as u64 == length,
        "cellular report {} changed while it was read",
        path.display()
    );
    let value: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse cellular report {}", path.display()))?;
    ensure!(
        value.is_object(),
        "cellular report must contain a JSON object"
    );
    let operation = value
        .get("operation")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(LoadedReport {
        sha256: sha256_hex(&bytes),
        operation,
        observed_at_unix_ms: observed_override.map_or_else(|| system_time_unix_ms(modified), Ok)?,
        value,
    })
}

pub(super) fn validate_state(state: &InventoryFile) -> Result<()> {
    ensure!(
        state.schema_version == SCHEMA_VERSION && state.operation == STATE_OPERATION,
        "unsupported cellular inventory state schema"
    );
    ensure!(
        state.cells.len() <= MAX_INVENTORY_CELLS
            && state.source_reports.len() <= MAX_SOURCE_REPORTS,
        "cellular inventory state exceeds its supported size"
    );
    let sources: BTreeSet<&str> = state
        .source_reports
        .iter()
        .map(|report| report.sha256.as_str())
        .collect();
    ensure!(
        sources.len() == state.source_reports.len()
            && sources
                .iter()
                .all(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())),
        "cellular inventory contains an invalid or duplicate source digest"
    );
    let mut keys = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    for entry in &state.cells {
        ensure!(
            !entry.key.is_empty()
                && keys.insert(&entry.key)
                && entry.first_observed_at_unix_ms <= entry.last_observed_at_unix_ms
                && entry.observation_count > 0
                && entry.report_count == entry.report_sources.len() as u64
                && entry.report_count <= entry.observation_count
                && entry
                    .report_sources
                    .contains(&entry.last_source_report_sha256)
                && entry
                    .report_sources
                    .iter()
                    .all(|hash| sources.contains(hash.as_str()))
                && entry.measurements.is_valid()
                && entry.latest_configuration.is_object()
                && entry.configurations.len() <= MAX_CONFIGURATION_HISTORY,
            "cellular inventory state contains an invalid cell entry"
        );
        ensure!(
            entry
                .global_aliases
                .iter()
                .all(|alias| aliases.insert(alias))
                && if entry.identity.basis.is_global() {
                    entry.global_aliases.contains(&entry.key)
                        && entry.last_global_at_unix_ms.is_some_and(|time| {
                            (entry.first_observed_at_unix_ms..=entry.last_observed_at_unix_ms)
                                .contains(&time)
                        })
                        && super::global_keys(&entry.identity)
                            .all(|key| entry.global_aliases.contains(&key))
                } else {
                    entry.global_aliases.is_empty()
                        && entry.last_global_at_unix_ms.is_none()
                        && entry.physical_aliases.contains(&entry.key)
                },
            "cellular inventory contains inconsistent cell aliases"
        );
        ensure!(
            entry.activity.is_valid(),
            "cellular inventory contains inconsistent checked activity"
        );
        match entry.identity.rat {
            Rat::Lte => ensure!(
                entry.identity.physical_cell_id.is_none_or(|pci| pci < 504)
                    && entry
                        .identity
                        .cell_identity
                        .is_none_or(|value| value < (1_u64 << 28)),
                "cellular inventory state contains an invalid LTE identity"
            ),
            Rat::Nr => ensure!(
                entry.identity.physical_cell_id.is_none_or(|pci| pci < 1008)
                    && entry
                        .identity
                        .cell_identity
                        .is_none_or(|value| value < (1_u64 << 36)),
                "cellular inventory state contains an invalid NR identity"
            ),
            Rat::NbIot => ensure!(
                entry.identity.narrowband_cell_id.is_none_or(|id| id < 504)
                    && entry
                        .identity
                        .cell_identity
                        .is_none_or(|value| value < (1_u64 << 28)),
                "cellular inventory state contains an invalid NB-IoT identity"
            ),
            Rat::Gsm => ensure!(
                entry.identity.bsic.is_none_or(|bsic| bsic <= 63)
                    && entry
                        .identity
                        .cell_identity
                        .is_none_or(|value| value <= u64::from(u16::MAX)),
                "cellular inventory state contains an invalid GSM identity"
            ),
        }
    }
    Ok(())
}

pub(super) fn load_state(path: &Path, now_unix_ms: i64) -> Result<InventoryFile> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(InventoryFile::new(now_unix_ms))
        }
        Err(error) => Err(error).context("inspect cellular inventory state"),
        Ok(metadata) => {
            ensure!(
                !metadata.file_type().is_symlink(),
                "cellular inventory state must not be a symbolic link"
            );
            let (input, length) = file_pin::open_regular(path, MAX_STATE_BYTES)
                .context("open cellular inventory state")?;
            let mut bytes = Vec::with_capacity(usize::try_from(length).unwrap_or(usize::MAX));
            input
                .take(length + 1)
                .read_to_end(&mut bytes)
                .context("read cellular inventory state")?;
            ensure!(
                bytes.len() as u64 == length,
                "cellular inventory state changed while it was read"
            );
            #[derive(Deserialize)]
            struct Header {
                schema_version: u32,
            }
            let header: Header =
                serde_json::from_slice(&bytes).context("parse cellular inventory state header")?;
            ensure!(
                header.schema_version == SCHEMA_VERSION,
                "unsupported cellular inventory schema {}; rebuild a new state from the original reports for schema {SCHEMA_VERSION}",
                header.schema_version
            );
            let state: InventoryFile =
                serde_json::from_slice(&bytes).context("parse cellular inventory state")?;
            validate_state(&state)?;
            Ok(state)
        }
    }
}

pub(super) struct StateLock {
    _file: File,
}

pub(super) fn lock_state(path: &Path) -> Result<StateLock> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure!(
        parent.is_dir(),
        "cellular inventory state parent must exist"
    );
    let mut lock_name = path
        .file_name()
        .context("cellular inventory state needs a file name")?
        .to_os_string();
    lock_name.push(".lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(parent.join(lock_name))
        .context("open cellular inventory lock")?;
    file.try_lock()
        .map_err(|error| io::Error::other(format!("lock cellular inventory state: {error}")))?;
    Ok(StateLock { _file: file })
}

pub(super) fn write_state(path: &Path, state: &InventoryFile) -> Result<()> {
    write_bounded_state(path, state, MAX_STATE_BYTES)
}

fn write_bounded_state(path: &Path, state: &InventoryFile, max_bytes: u64) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).context("stage cellular inventory state")?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer(&mut writer, state).context("serialize cellular inventory state")?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    let bytes = temporary.as_file().metadata()?.len();
    ensure!(
        bytes <= max_bytes,
        "cellular inventory state needs {bytes} bytes, exceeding its {max_bytes}-byte limit; previous inventory retained"
    );
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .context("publish cellular inventory state")?;
    File::open(parent)?
        .sync_all()
        .context("cellular inventory state was published, but syncing its parent failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_update_preserves_the_readable_previous_state() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("inventory.json");
        let state = InventoryFile::new(42);
        write_state(&path, &state)?;
        let bytes = fs::read(&path)?;
        let mut update = state.clone();
        update.updated_at_unix_ms = 43;
        let error = write_bounded_state(&path, &update, bytes.len() as u64 - 1).unwrap_err();
        assert!(error.to_string().contains("exceeding"));
        assert_eq!(fs::read(&path)?, bytes);
        assert_eq!(load_state(&path, 44)?, state);
        write_bounded_state(&path, &update, bytes.len() as u64)?;
        assert_eq!(load_state(&path, 44)?, update);
        Ok(())
    }
}
