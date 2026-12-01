//! Translate repeated downlink synchronization and CRC-verified broadcast information.

mod details;
mod lte;
mod nr;
#[cfg(test)]
mod tests;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, value::to_raw_value};

use super::RecordSink;
use crate::evidence::kind::Named;
use crate::evidence::{Counts, Frame, Preview};
use crate::scan::ScanPlan;
use details::{Details, Radio};
pub(super) use lte::Lte;
pub(super) use nr::Nr;

#[derive(Deserialize)]
struct Dwell<T> {
    tune_directory: String,
    #[serde(flatten)]
    outcome: Outcome<T>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome<T> {
    ShortDwell,
    Replayed { replay: T },
}

struct Findings<'a, 'sink> {
    name: &'static str,
    cells: u64,
    broadcasts: u64,
    preview: Preview,
    emit: &'a mut RecordSink<'sink>,
}

impl<'a, 'sink> Findings<'a, 'sink> {
    fn new(name: &'static str, emit: &'a mut RecordSink<'sink>) -> Self {
        Self {
            name,
            emit,
            cells: 0,
            broadcasts: 0,
            preview: Preview::default(),
        }
    }

    fn finish(
        self,
        exposure: u64,
        expected_cells: u64,
        expected_broadcasts: u64,
        counts: &mut Counts,
        groups: &mut Vec<Preview>,
    ) -> Result<()> {
        ensure!(
            expected_cells == self.cells && expected_broadcasts == self.broadcasts,
            "{} published totals differ from decoded cells or broadcasts",
            self.name
        );
        ensure!(
            exposure != 0 || self.cells == 0,
            "{} cells without replayed samples",
            self.name
        );
        if exposure != 0 {
            counts.validated.insert(self.name.into(), self.cells);
        }
        groups.push(self.preview);
        Ok(())
    }

    fn record(
        &mut self,
        kind: Named,
        tune: &str,
        pci: u16,
        frequency_hz: u64,
        summary: String,
        data: Value,
    ) -> Result<()> {
        let raw = to_raw_value(&data)?;
        let frame = Frame {
            kind: kind.into(),
            transmitter: Some(format!("Physical cell ID {pci}")),
            frequency_hz: Some(frequency_hz),
            message: summary,
            detail: None,
        };
        (self.emit)(&frame, &raw, Some(tune))?;
        self.cells += 1;
        self.preview.observe(&frame, &data);
        Ok(())
    }
}

pub(super) fn collect(
    lte: Option<Lte>,
    nr: Option<Nr>,
    plan: &ScanPlan,
    counts: &mut Counts,
    groups: &mut Vec<Preview>,
    emit: &mut RecordSink<'_>,
) -> Result<()> {
    ensure!(
        (lte.is_some(), nr.is_some()) == (plan.lte, plan.nr),
        "cellular replay differs from selected lanes"
    );
    if let Some(lte) = lte {
        let mut out = Findings::new("LTE", emit);
        let (samples, cells, broadcasts) = (
            lte.replayed_iq_samples,
            lte.cell_reports,
            lte.pbch_cell_reports,
        );
        lte.collect(plan, &mut out)?;
        out.finish(samples, cells, broadcasts, counts, groups)?;
    }
    if let Some(nr) = nr {
        let mut out = Findings::new("5G NR", emit);
        let (samples, cells, broadcasts) = (
            nr.work.replayed_iq_samples,
            nr.cell_reports,
            nr.pbch_reports,
        );
        nr.collect(plan, &mut out)?;
        out.finish(samples, cells, broadcasts, counts, groups)?;
    }
    Ok(())
}

fn strongest(observations: &[Value], field: &str) -> Option<f64> {
    observations
        .iter()
        .filter_map(|observation| observation[field].as_f64())
        .filter(|score| score.is_finite())
        .max_by(f64::total_cmp)
}
