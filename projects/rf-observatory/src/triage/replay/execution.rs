//! Register each prepared decoder with its matching shared-IQ execution mode.

use super::analyzers::Analyzer;
use super::{Sensor, shared};
use anyhow::Result;
use std::sync::atomic::AtomicBool;

/// Prepare shared source reads and optionally run them. Routing and execution
/// use the same per-analyzer registration so the buffered and streaming sets agree.
pub(super) fn shared_reads<'a>(
    analyzers: &mut [Analyzer<'a>],
    preview: bool,
    stop: &AtomicBool,
) -> Result<shared::Work> {
    let mut plan = shared::Plan::default();
    let mut buffered: Vec<&mut dyn shared::Task<'a>> = Vec::new();
    let mut streamed: Vec<&mut dyn shared::StreamingTask<'a>> = Vec::new();
    for analyzer in analyzers {
        match analyzer {
            Analyzer::Aprs(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Channels(_, decoder) => {
                plan.add_streaming(decoder.requests())?;
                streamed.push(decoder);
            }
            Analyzer::DmrRaster(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Adsb(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Lora(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Lte(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Nr(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder.as_mut());
            }
            Analyzer::Rds(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Morse(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
            Analyzer::Ook(decoder) => {
                plan.add_streaming(decoder.requests())?;
                streamed.push(decoder.as_mut());
            }
            Analyzer::Sensor(Sensor::Efergy, decoder) => {
                plan.add_streaming(decoder.requests())?;
                streamed.push(decoder.as_mut());
            }
            Analyzer::Sensor(_, decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder.as_mut());
            }
            Analyzer::Rs41Raster(decoder) => {
                plan.add(decoder.requests())?;
                buffered.push(decoder);
            }
        }
    }
    let work = plan.prepare();
    if !preview {
        plan.replay(&mut buffered, &mut streamed, stop)?;
    }
    Ok(work)
}
