//! Receive, survey and generate finite IQ inputs.

use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::{Result, ensure};
use serde_json::json;

use super::{Fixture, Receive, Survey, station_words};
use crate::{
    MAX_SAMPLES, SAMPLE_RATE, budget, center_hz, directory, json_file, new_file, receiver, spectrum,
};

impl Receive {
    pub(super) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        let center = center_hz(self.center_mhz)?;
        let words = station_words(center, &self.stations)?;
        let timeout = budget(self.timeout, 3600.0)?;
        ensure!(
            (1..=MAX_SAMPLES).contains(&self.max_samples),
            "max samples must be 1..={MAX_SAMPLES}"
        );
        let input = self.input.canonicalize()?;
        let output = directory(
            root,
            self.output.as_deref(),
            "artifacts/rf-observatory/receive",
        )?;
        json_file(
            &output.join("request.json"),
            &json!({"input":input,"center_frequency_hz":center,"sample_rate_hz":SAMPLE_RATE,"stations_mhz":self.stations,"tuning_words":words,"mode":"host_reference_not_fpga_execution"}),
        )?;
        let report = receiver::receive(&input, &output, &words, self.max_samples, timeout, stop)?;
        json_file(&output.join("receive.json"), &report)?;
        println!(
            "Decoded {} samples across {} reference channels. Output: {}",
            report.input_samples,
            words.len(),
            output.display()
        );
        Ok(())
    }
}

impl Survey {
    pub(super) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        let center = center_hz(self.center_mhz)?;
        ensure!(
            (1..=MAX_SAMPLES).contains(&self.max_samples),
            "invalid sample limit"
        );
        ensure!((1..=512).contains(&self.windows), "windows must be 1..=512");
        let input = self.input.canonicalize()?;
        let output = directory(
            root,
            self.output.as_deref(),
            "artifacts/rf-observatory/spectrum",
        )?;
        let (report, events) = if self.events {
            let band = if self.include_band_edges {
                spectrum::EventBand::Full
            } else {
                spectrum::EventBand::Inner
            };
            let stride = if self.overlap_events {
                spectrum::EventStride::HalfWindow
            } else {
                spectrum::EventStride::Contiguous
            };
            let (report, events) = spectrum::survey_with_events(
                &input,
                center,
                self.max_samples,
                band,
                stride,
                self.active_window_ranges,
                stop,
            )?;
            (report, Some(events))
        } else if self.dense {
            (
                spectrum::survey_dense(&input, center, self.max_samples, stop)?,
                None,
            )
        } else {
            (
                spectrum::survey(&input, center, self.max_samples, self.windows, stop)?,
                None,
            )
        };
        json_file(&output.join("spectrum.json"), &report)?;
        let mut csv = BufWriter::new(new_file(&output.join("spectrum.csv"))?);
        writeln!(csv, "frequency_hz,relative_power_db")?;
        for bin in &report.bins {
            writeln!(csv, "{:.3},{:.6}", bin.frequency_hz, bin.relative_power_db)?;
        }
        csv.flush()?;
        csv.get_ref().sync_all()?;
        if let Some(events) = events {
            json_file(&output.join("events.json"), &events)?;
        }
        println!(
            "Averaged {} FFT windows; energy-ranked centers outside the center guard (not verified stations):",
            report.windows
        );
        for candidate in &report.candidates {
            println!(
                "{:.3} MHz ({:.1} dB relative)",
                candidate.frequency_hz / 1_000_000.0,
                candidate.relative_power_db
            );
        }
        println!("Unclassified activity regions (relative heuristic, not protocol identity):");
        if report.activity_detection.regions.is_empty() {
            println!("none");
        }
        for region in &report.activity_detection.regions {
            println!(
                "{:.3}-{:.3} MHz, strongest trigger cell {:.3} MHz, {} cells, mean excess {:.1} dB, transient excess {:.1} dB, maximum sampled-window hit fraction {:.3} (not occupancy)",
                region.lower_frequency_hz / 1_000_000.0,
                region.upper_frequency_hz / 1_000_000.0,
                region.strongest_trigger_cell_frequency_hz / 1_000_000.0,
                region.cell_count,
                region.maximum_mean_excess_db,
                region.maximum_transient_excess_db,
                region.maximum_sampled_window_hit_fraction,
            );
        }
        println!("Output: {}", output.display());
        Ok(())
    }
}

impl Fixture {
    pub(super) fn run(self, root: &Path, stop: &AtomicBool) -> Result<()> {
        budget(self.duration, 1.0)?;
        let samples = (self.duration * f64::from(SAMPLE_RATE)).round() as u64;
        ensure!(samples >= 400, "fixture needs at least 400 samples");
        let output = directory(
            root,
            self.output.as_deref(),
            "artifacts/rf-observatory/fixture",
        )?;
        receiver::fixture(&output, samples, stop)?;
        println!("Synthetic IQ fixture: {}", output.display());
        Ok(())
    }
}
