//! Link physical and broadcast identities and maintain per-cell histories.

use super::{
    ActivityTotals, CellObservation, CellUpdate, CellUpdateStatus, ConfigurationRecord, Finding,
    Identity, InventoryEntry, InventoryFile, LatestMeasurements, MAX_CONFIGURATION_HISTORY,
    MAX_INVENTORY_CELLS, MeasurementHistory, assess_observation, configuration_sha256, global_keys,
    merge_configuration,
};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

fn insert_unique<T: Ord>(values: &mut Vec<T>, value: T) {
    if let Err(index) = values.binary_search(&value) {
        values.insert(index, value);
    }
}

fn entry_index(state: &InventoryFile, key: &str) -> Option<usize> {
    state.cells.iter().position(|entry| entry.key == key)
}

fn alias_indices(state: &InventoryFile, alias: &str) -> Vec<usize> {
    state
        .cells
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            (entry.key == alias || entry.physical_aliases.iter().any(|value| value == alias))
                .then_some(index)
        })
        .collect()
}

fn merge_configurations(target: &mut InventoryEntry, source: InventoryEntry) {
    let mut by_hash: BTreeMap<String, ConfigurationRecord> = BTreeMap::new();
    for record in target.configurations.drain(..).chain(source.configurations) {
        match by_hash.get_mut(&record.sha256) {
            Some(existing) => {
                existing.first_observed_at_unix_ms = existing
                    .first_observed_at_unix_ms
                    .min(record.first_observed_at_unix_ms);
                existing.last_observed_at_unix_ms = existing
                    .last_observed_at_unix_ms
                    .max(record.last_observed_at_unix_ms);
                existing.observation_count += record.observation_count;
            }
            None => {
                by_hash.insert(record.sha256.clone(), record);
            }
        }
    }
    let mut records: Vec<_> = by_hash.into_values().collect();
    records.sort_by_key(|record| (record.last_observed_at_unix_ms, record.sha256.clone()));
    if records.len() > MAX_CONFIGURATION_HISTORY {
        let omitted = records.len() - MAX_CONFIGURATION_HISTORY;
        target.omitted_configuration_count += omitted as u64;
        records.drain(..omitted);
    }
    target.configurations = records;
}

fn merge_entry(target: &mut InventoryEntry, source: InventoryEntry) -> Result<()> {
    let source_is_latest = source.last_observed_at_unix_ms > target.last_observed_at_unix_ms;
    target.first_observed_at_unix_ms = target
        .first_observed_at_unix_ms
        .min(source.first_observed_at_unix_ms);
    target.last_observed_at_unix_ms = target
        .last_observed_at_unix_ms
        .max(source.last_observed_at_unix_ms);
    target.observation_count += source.observation_count;
    target
        .report_sources
        .extend(source.report_sources.iter().cloned());
    target.report_count = target.report_sources.len() as u64;
    target
        .global_aliases
        .extend(source.global_aliases.iter().cloned());
    for alias in source.physical_aliases.clone() {
        if !target.physical_aliases.contains(&alias) {
            target.physical_aliases.push(alias);
        }
    }
    target.physical_aliases.sort();
    target.physical_aliases.dedup();
    for value in source.frequencies_hz.clone() {
        insert_unique(&mut target.frequencies_hz, value);
    }
    for value in source.bands.clone() {
        insert_unique(&mut target.bands, value);
    }
    for value in source.physical_cell_ids.clone() {
        insert_unique(&mut target.physical_cell_ids, value);
    }
    record_identity(
        target,
        &source.identity,
        source.last_global_at_unix_ms,
        source_is_latest,
    );
    if source_is_latest {
        merge_configuration(
            &mut target.latest_configuration,
            &source.latest_configuration,
        );
        target.latest_measurements = source.latest_measurements;
        target.last_source_report_sha256 = source.last_source_report_sha256.clone();
    }
    target.measurements.merge(source.measurements);
    target.activity.merge(source.activity)?;
    target.pbch_confirmed_observations += source.pbch_confirmed_observations;
    target.sib1_confirmed_observations += source.sib1_confirmed_observations;
    target.omitted_configuration_count += source.omitted_configuration_count;
    merge_configurations(target, source);
    Ok(())
}

fn status_priority(status: CellUpdateStatus) -> u8 {
    match status {
        CellUpdateStatus::New => 0,
        CellUpdateStatus::IdentityLinked => 1,
        CellUpdateStatus::Updated => 2,
    }
}

fn migrate_update(
    updates: &mut BTreeMap<String, CellUpdate>,
    from: &str,
    to: &str,
    initially_known: bool,
) {
    if from == to {
        return;
    }
    let Some(mut source) = updates.remove(from) else {
        return;
    };
    if initially_known && source.status == CellUpdateStatus::New {
        source.status = CellUpdateStatus::IdentityLinked;
    }
    match updates.get_mut(to) {
        Some(target) => {
            target.observations_in_update += source.observations_in_update;
            target.findings.extend(source.findings);
            if status_priority(source.status) < status_priority(target.status) {
                target.status = source.status;
            }
        }
        None => {
            source.key = to.to_owned();
            updates.insert(to.to_owned(), source);
        }
    }
}

pub(super) fn new_entry(key: String, observation: &CellObservation) -> InventoryEntry {
    InventoryEntry {
        key,
        identity: observation.identity.clone(),
        physical_aliases: Vec::new(),
        global_aliases: BTreeSet::new(),
        last_global_at_unix_ms: None,
        report_sources: BTreeSet::new(),
        first_observed_at_unix_ms: observation.observed_at_unix_ms,
        last_observed_at_unix_ms: observation.observed_at_unix_ms,
        observation_count: 0,
        report_count: 0,
        frequencies_hz: Vec::new(),
        bands: Vec::new(),
        physical_cell_ids: Vec::new(),
        latest_configuration: observation.configuration.clone(),
        configurations: Vec::new(),
        omitted_configuration_count: 0,
        measurements: MeasurementHistory::default(),
        latest_measurements: LatestMeasurements::default(),
        activity: ActivityTotals::default(),
        pbch_confirmed_observations: 0,
        sib1_confirmed_observations: 0,
        last_source_report_sha256: String::new(),
    }
}

fn record_configuration(entry: &mut InventoryEntry, observation: &CellObservation) {
    let sha256 = configuration_sha256(&observation.configuration);
    if let Some(record) = entry
        .configurations
        .iter_mut()
        .find(|record| record.sha256 == sha256)
    {
        record.first_observed_at_unix_ms = record
            .first_observed_at_unix_ms
            .min(observation.observed_at_unix_ms);
        record.last_observed_at_unix_ms = record
            .last_observed_at_unix_ms
            .max(observation.observed_at_unix_ms);
        record.observation_count += 1;
        return;
    }
    if entry.configurations.len() >= MAX_CONFIGURATION_HISTORY
        && let Some(oldest) = entry
            .configurations
            .iter()
            .enumerate()
            .min_by_key(|(_, record)| record.last_observed_at_unix_ms)
            .map(|(index, _)| index)
    {
        entry.omitted_configuration_count += 1;
        if entry.configurations[oldest].last_observed_at_unix_ms > observation.observed_at_unix_ms {
            return;
        }
        entry.configurations.remove(oldest);
    }
    entry.configurations.push(ConfigurationRecord {
        sha256,
        first_observed_at_unix_ms: observation.observed_at_unix_ms,
        last_observed_at_unix_ms: observation.observed_at_unix_ms,
        observation_count: 1,
        configuration: observation.configuration.clone(),
    });
    entry
        .configurations
        .sort_by_key(|record| (record.first_observed_at_unix_ms, record.sha256.clone()));
}

/// Global broadcast fields and physical synchronization fields have independent
/// observation times. A later sync-only read can update a PCI without a new TAC.
fn record_identity(
    entry: &mut InventoryEntry,
    observed: &Identity,
    global_at: Option<i64>,
    latest_physical: bool,
) {
    if let Some(at) = global_at
        && entry
            .last_global_at_unix_ms
            .is_none_or(|previous| at >= previous)
    {
        entry.identity.basis = observed.basis;
        entry.identity.plmns.clone_from(&observed.plmns);
        entry.identity.tracking_area_code = observed.tracking_area_code;
        entry.identity.cell_identity = observed.cell_identity;
        entry.last_global_at_unix_ms = Some(at);
    }
    if latest_physical {
        entry.identity.physical_cell_id = observed.physical_cell_id;
        entry.identity.narrowband_cell_id = observed.narrowband_cell_id;
        entry.identity.bsic = observed.bsic;
    }
}

fn apply_to_entry(
    entry: &mut InventoryEntry,
    observation: &CellObservation,
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let is_latest = observation.observed_at_unix_ms >= entry.last_observed_at_unix_ms;
    entry
        .global_aliases
        .extend(global_keys(&observation.identity));
    record_identity(
        entry,
        &observation.identity,
        observation
            .global_key
            .as_ref()
            .map(|_| observation.observed_at_unix_ms),
        is_latest,
    );
    entry.first_observed_at_unix_ms = entry
        .first_observed_at_unix_ms
        .min(observation.observed_at_unix_ms);
    entry.last_observed_at_unix_ms = entry
        .last_observed_at_unix_ms
        .max(observation.observed_at_unix_ms);
    entry.observation_count += 1;
    if entry
        .report_sources
        .insert(observation.source_sha256.clone())
    {
        entry.report_count += 1;
    }
    if !entry.physical_aliases.contains(&observation.physical_alias) {
        entry
            .physical_aliases
            .push(observation.physical_alias.clone());
        entry.physical_aliases.sort();
    }
    if let Some(frequency) = observation.frequency_hz {
        insert_unique(&mut entry.frequencies_hz, frequency);
    }
    for band in &observation.bands {
        insert_unique(&mut entry.bands, *band);
    }
    if let Some(pci) = observation.identity.physical_cell_id {
        insert_unique(&mut entry.physical_cell_ids, pci);
    }
    record_configuration(entry, observation);
    if is_latest {
        let mut merged = entry.latest_configuration.clone();
        merge_configuration(&mut merged, &observation.configuration);
        entry.latest_configuration = merged;
    }
    entry.measurements.add(&observation.measurements);
    if is_latest {
        let sample = observation.measurements;
        if sample.mean_carrier_offset_hz.is_some() {
            entry.latest_measurements.mean_carrier_offset_hz = sample.mean_carrier_offset_hz;
        }
        if sample.timing_drift_ppm.is_some() {
            entry.latest_measurements.timing_drift_ppm = sample.timing_drift_ppm;
        }
        if sample.strongest_sync_score.is_some() {
            entry.latest_measurements.strongest_sync_score = sample.strongest_sync_score;
        }
        if sample.secondary_sync_score.is_some() {
            entry.latest_measurements.secondary_sync_score = sample.secondary_sync_score;
        }
        if sample.differential.is_some() {
            entry.latest_measurements.differential = sample.differential;
        }
        entry.last_source_report_sha256 = observation.source_sha256.clone();
    }
    entry.activity.record(observation, is_latest, findings)?;
    entry.pbch_confirmed_observations += u64::from(observation.pbch_confirmed);
    entry.sib1_confirmed_observations += u64::from(observation.sib1_confirmed);
    Ok(())
}

pub(super) struct InitialInventory {
    keys: BTreeSet<String>,
    aliases: BTreeSet<String>,
}

impl InitialInventory {
    pub(super) fn from_state(state: &InventoryFile) -> Self {
        let mut aliases = BTreeSet::new();
        for entry in &state.cells {
            aliases.insert(entry.key.clone());
            aliases.extend(entry.physical_aliases.iter().cloned());
        }
        Self {
            keys: state
                .cells
                .iter()
                .flat_map(|entry| entry.global_aliases.iter().cloned())
                .collect(),
            aliases,
        }
    }

    fn knows(&self, observation: &CellObservation) -> bool {
        self.aliases.contains(&observation.physical_alias)
            || global_keys(&observation.identity).any(|key| self.keys.contains(&key))
    }
}

pub(super) fn apply_observation(
    state: &mut InventoryFile,
    observation: &CellObservation,
    initial: &InitialInventory,
    updates: &mut BTreeMap<String, CellUpdate>,
) -> Result<()> {
    let initially_known = initial.knows(observation);
    let mut promoted = false;
    let mut ambiguous = false;
    let mut reassigned_key = None;
    let target_key = if let Some(preferred) = &observation.global_key {
        let aliases: BTreeSet<_> = global_keys(&observation.identity).collect();
        // A shared cell advertises one global identifier per PLMN. A later
        // broadcast can bridge two earlier disjoint PLMN sets.
        let mut matches: Vec<_> = state
            .cells
            .iter()
            .filter(|entry| !entry.global_aliases.is_disjoint(&aliases))
            .map(|entry| entry.key.clone())
            .collect();
        matches.sort();
        let global_key = matches.first().unwrap_or(preferred).clone();
        for redundant in matches.iter().skip(1) {
            let index = entry_index(state, redundant).context("missing shared-network alias")?;
            let source = state.cells.remove(index);
            let index = entry_index(state, &global_key).context("missing shared-network cell")?;
            merge_entry(&mut state.cells[index], source)?;
            migrate_update(updates, redundant, &global_key, initially_known);
        }
        let aliases = alias_indices(state, &observation.physical_alias);
        let already_linked = aliases
            .iter()
            .any(|&index| state.cells[index].key == global_key);
        let prior = aliases
            .iter()
            .map(|&index| &state.cells[index])
            .filter(|entry| {
                entry.identity.basis.is_global()
                    && entry.key != global_key
                    && entry.last_observed_at_unix_ms <= observation.observed_at_unix_ms
            })
            .max_by_key(|entry| entry.last_observed_at_unix_ms);
        if !already_linked && let Some(previous) = prior {
            reassigned_key = Some(previous.key.clone());
        }
        let contested = aliases.iter().any(|&index| {
            state.cells[index].identity.basis.is_global() && state.cells[index].key != global_key
        });
        if !contested
            && let Some(provisional) = aliases.iter().copied().find(|&index| {
                state.cells[index].key == observation.physical_alias
                    && !state.cells[index].identity.basis.is_global()
            })
        {
            if let Some(global_index) = entry_index(state, &global_key) {
                if global_index != provisional {
                    let source = state.cells.remove(provisional);
                    let global_index = entry_index(state, &global_key)
                        .context("global inventory entry disappeared during linking")?;
                    merge_entry(&mut state.cells[global_index], source)?;
                    promoted = true;
                }
            } else {
                state.cells[provisional].key = global_key.clone();
                promoted = true;
            }
            if promoted {
                migrate_update(
                    updates,
                    &observation.physical_alias,
                    &global_key,
                    initially_known,
                );
            }
        }
        global_key
    } else {
        let aliases = alias_indices(state, &observation.physical_alias);
        match aliases.as_slice() {
            [] => observation.physical_alias.clone(),
            [index] => state.cells[*index].key.clone(),
            _ => {
                ambiguous = true;
                observation.physical_alias.clone()
            }
        }
    };

    let baseline = entry_index(state, &target_key).map(|index| &state.cells[index]);
    let mut findings = assess_observation(
        baseline,
        observation,
        reassigned_key.as_deref(),
        ambiguous,
        promoted,
    );
    let status = if baseline.is_none() && !updates.contains_key(&target_key) {
        CellUpdateStatus::New
    } else if promoted && initially_known {
        CellUpdateStatus::IdentityLinked
    } else if updates
        .get(&target_key)
        .is_some_and(|update| update.status == CellUpdateStatus::New)
    {
        CellUpdateStatus::New
    } else if promoted {
        CellUpdateStatus::IdentityLinked
    } else {
        CellUpdateStatus::Updated
    };

    let index = match entry_index(state, &target_key) {
        Some(index) => index,
        None => {
            ensure!(
                state.cells.len() < MAX_INVENTORY_CELLS,
                "cellular inventory would exceed {MAX_INVENTORY_CELLS} cells"
            );
            state.cells.push(new_entry(target_key.clone(), observation));
            state.cells.len() - 1
        }
    };
    apply_to_entry(&mut state.cells[index], observation, &mut findings)?;

    let update = updates
        .entry(target_key.clone())
        .or_insert_with(|| CellUpdate {
            key: target_key.clone(),
            identity: observation.identity.clone(),
            status,
            observations_in_update: 0,
            findings: Vec::new(),
        });
    if status_priority(status) < status_priority(update.status) {
        update.status = status;
    }
    update.identity = state.cells[index].identity.clone();
    update.observations_in_update += 1;
    update.findings.extend(findings);
    Ok(())
}
