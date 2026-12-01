//! Analyze and publish saved FPGA transport records.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::{Result, ensure};

use super::{AnalyzeFpga, AnalyzeProfile2};
use crate::{center_hz, directory, fpga_analysis, profile2_analysis};

impl AnalyzeFpga {
    pub(super) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        if let Some(limit) = self.max_records {
            ensure!(limit > 0, "max records must be positive");
        }
        ensure!((1..=512).contains(&self.windows), "windows must be 1..=512");
        let center = self.center_mhz.map(center_hz).transpose()?;
        let input = self.input.canonicalize()?;
        let output = directory(
            root,
            self.output.as_deref(),
            "artifacts/rf-observatory/fpga-analysis",
        )?;
        let analysis =
            fpga_analysis::analyze(&input, self.max_records, self.windows, center, stop)?;
        fpga_analysis::publish(&output, &analysis, stop)?;
        println!(
            "Analyzed {} validated profile-1 records from {}. Relative digital results: {}",
            analysis.records(),
            analysis.receiver().unwrap_or("unknown receiver"),
            output.display()
        );
        Ok(())
    }
}

impl AnalyzeProfile2 {
    pub(super) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        if let Some(limit) = self.max_data_records {
            ensure!(limit > 0, "max data records must be positive");
        }
        let analysis = profile2_analysis::analyze(&self.input, self.max_data_records, stop)?;
        let output = directory(
            root,
            self.output.as_deref(),
            "artifacts/rf-observatory/profile2-analysis",
        )?;
        profile2_analysis::publish(&output, &analysis, stop)?;
        println!(
            "Analyzed {} validated profile-2 DATA records from {}. Offline digital-count report: {}",
            analysis.data_records(),
            analysis.receiver(),
            output.display()
        );
        Ok(())
    }
}
