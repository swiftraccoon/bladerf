//! Translate requested decoders into typed, budget-checked plans for one capture.

use super::{
    AnalyzerWork, CompletedCapture, DmrBounds, LteRange, MorseProfile, NrProfile, Profile,
    Protocol, ReplayLimits, Rs41Bounds, Selection, Sensor, adsb_sweep, aprs_sweep, channel_sweep,
    dmr_raster, lora_sweep, lte_sweep, morse_sweep, nr_sweep, ook_sweep, rds_sweep, rs41_raster,
    sensor_sweep,
};
use crate::identify::DEFAULT_RETAINED_FRAMES;
use crate::{efergy, ook, tpms, uat, wh51, ws90};
use anyhow::{Result, ensure};
use std::sync::atomic::AtomicBool;

impl Sensor {
    pub(super) fn budget_name(self) -> &'static str {
        match self {
            Self::Efergy => "efergy",
            Self::Wh51 => "wh51",
            Self::Ws90 => "ws90",
            Self::Tpms => "tpms",
            Self::Rs41 => "rs41",
        }
    }

    fn retained_frames(self) -> usize {
        match self {
            Self::Efergy => efergy::DEFAULT_RETAINED_FRAMES,
            Self::Wh51 => wh51::DEFAULT_RETAINED_FRAMES,
            Self::Ws90 => ws90::DEFAULT_RETAINED_FRAMES,
            Self::Tpms => tpms::DEFAULT_RETAINED_FRAMES,
            Self::Rs41 => DEFAULT_RETAINED_FRAMES,
        }
    }
}

pub(super) enum Request {
    Aprs(Vec<u64>),
    Channels(Protocol, Vec<u64>),
    DmrRaster(DmrBounds),
    Adsb,
    Lora(Vec<Profile>),
    Lte(LteRange, bool, bool, bool, bool),
    NrProfiles(Vec<NrProfile>, bool, bool, bool, bool),
    NrRaster(nr_sweep::RasterArgs, bool, bool, bool, bool),
    Rds(Vec<u64>),
    Morse(Vec<MorseProfile>),
    Ook(u64),
    Sensor(Sensor, u64),
    Rs41Raster(Rs41Bounds),
}

impl Selection {
    pub(super) fn requests(self) -> Result<Vec<Request>> {
        ensure!(
            !self.nr_pbch || !self.nr_profile.is_empty() || self.nr_raster.nr_raster,
            "--nr-pbch requires --nr-profile or --nr-raster"
        );
        let channels = |protocol, frequencies: Vec<u64>| {
            (!frequencies.is_empty()).then_some(Request::Channels(protocol, frequencies))
        };
        let nr = if self.nr_raster.nr_raster {
            Some(Request::NrRaster(
                self.nr_raster,
                self.nr_pbch,
                self.nr_sib1,
                self.nr_paging,
                self.nr_system_information,
            ))
        } else {
            (!self.nr_profile.is_empty()).then_some(Request::NrProfiles(
                self.nr_profile,
                self.nr_pbch,
                self.nr_sib1,
                self.nr_paging,
                self.nr_system_information,
            ))
        };
        let requests: Vec<_> = [
            (!self.aprs_channel_hz.is_empty()).then_some(Request::Aprs(self.aprs_channel_hz)),
            channels(Protocol::Ais, self.ais_channel_hz),
            channels(Protocol::Dmr, self.dmr_channel_hz),
            self.dmr_raster_hz.map(Request::DmrRaster),
            channels(Protocol::Dect, self.dect_channel_hz),
            channels(Protocol::Halow, self.halow_channel_hz),
            channels(Protocol::Scm, self.scm_channel_hz),
            channels(Protocol::ScmPlus, self.scm_plus_channel_hz),
            self.adsb.then_some(Request::Adsb),
            self.uat
                .then(|| Request::Channels(Protocol::Uat, vec![uat::CHANNEL_HZ])),
            (!self.lora_profile.is_empty()).then_some(Request::Lora(self.lora_profile)),
            self.lte_range_hz.map(|range| {
                Request::Lte(
                    range,
                    self.lte_pbch,
                    self.lte_sib1,
                    self.lte_paging,
                    self.lte_system_information,
                )
            }),
            nr,
            (!self.rds_channel_hz.is_empty()).then_some(Request::Rds(self.rds_channel_hz)),
            (!self.morse_profile.is_empty()).then_some(Request::Morse(self.morse_profile)),
            self.ook_channel_hz.map(Request::Ook),
            self.efergy_channel_hz
                .map(|hz| Request::Sensor(Sensor::Efergy, hz)),
            self.wh51_channel_hz
                .map(|hz| Request::Sensor(Sensor::Wh51, hz)),
            self.ws90_channel_hz
                .map(|hz| Request::Sensor(Sensor::Ws90, hz)),
            self.tpms_channel_hz
                .map(|hz| Request::Sensor(Sensor::Tpms, hz)),
            self.rs41_channel_hz
                .map(|hz| Request::Sensor(Sensor::Rs41, hz)),
            self.rs41_raster_hz.map(Request::Rs41Raster),
        ]
        .into_iter()
        .flatten()
        .collect();
        ensure!(!requests.is_empty(), "select at least one replay analyzer");
        Ok(requests)
    }
}

/// One prepared decoder with its validated routes, limits and output type.
pub(super) enum Analyzer<'a> {
    Aprs(aprs_sweep::Plan<'a>),
    Channels(Protocol, channel_sweep::Plan<'a>),
    DmrRaster(dmr_raster::Plan<'a>),
    Adsb(adsb_sweep::Plan<'a>),
    Lora(lora_sweep::Plan<'a>),
    Lte(lte_sweep::Plan<'a>),
    Nr(Box<nr_sweep::Plan<'a>>),
    Rds(rds_sweep::Plan<'a>),
    Morse(morse_sweep::Plan<'a>),
    Ook(Box<ook_sweep::Plan<'a>>),
    Sensor(Sensor, Box<sensor_sweep::Plan<'a>>),
    Rs41Raster(rs41_raster::Plan<'a>),
}

impl Request {
    pub(super) fn prepare<'a>(
        self,
        capture: &'a CompletedCapture,
        limits: ReplayLimits,
        stop: &AtomicBool,
    ) -> Result<Analyzer<'a>> {
        let prefix = limits.general_prefix();
        let total = limits.max_total_samples;
        let channelized = limits.max_total_channelized_samples;
        Ok(match self {
            Self::Aprs(hz) => {
                Analyzer::Aprs(aprs_sweep::prepare(capture, &hz, prefix, total, stop)?)
            }
            Self::Channels(protocol, hz) => Analyzer::Channels(
                protocol,
                channel_sweep::prepare(
                    capture,
                    protocol,
                    &hz,
                    prefix,
                    total,
                    DEFAULT_RETAINED_FRAMES,
                    stop,
                )?,
            ),
            Self::DmrRaster(bounds) => Analyzer::DmrRaster(dmr_raster::Plan::prepare(
                capture,
                bounds,
                dmr_raster::Limits {
                    max_samples_per_dwell: prefix,
                    max_total_samples: total,
                    max_channelized_samples: channelized,
                    max_frames: DEFAULT_RETAINED_FRAMES,
                },
                stop,
            )?),
            Self::Adsb => Analyzer::Adsb(adsb_sweep::prepare(capture, prefix, total, stop)?),
            Self::Lora(profiles) => Analyzer::Lora(lora_sweep::prepare(
                capture,
                &profiles,
                prefix,
                limits.max_total_profile_samples,
                stop,
            )?),
            Self::Lte(range, pbch, sib1, paging, system_information) => Analyzer::Lte(
                lte_sweep::prepare(capture, range, limits.lte_prefix(), channelized, stop)?
                    .with_pbch(pbch)
                    .with_sib1(sib1)
                    .with_paging(paging)
                    .with_system_information(system_information),
            ),
            Self::NrProfiles(profiles, pbch, sib1, paging, system_information) => {
                Analyzer::Nr(Box::new(
                    nr_sweep::prepare(capture, &profiles, limits.nr_prefix(), channelized, stop)?
                        .with_pbch(pbch)
                        .with_sib1(sib1)
                        .with_paging(paging)
                        .with_system_information(system_information),
                ))
            }
            Self::NrRaster(raster, pbch, sib1, paging, system_information) => {
                Analyzer::Nr(Box::new(
                    nr_sweep::prepare_raster(
                        capture,
                        &raster,
                        limits.nr_prefix(),
                        channelized,
                        stop,
                    )?
                    .with_pbch(pbch)
                    .with_sib1(sib1)
                    .with_paging(paging)
                    .with_system_information(system_information),
                ))
            }
            Self::Rds(hz) => Analyzer::Rds(rds_sweep::prepare(
                capture,
                hz,
                prefix,
                limits.max_total_station_samples,
                stop,
            )?),
            Self::Morse(profiles) => Analyzer::Morse(morse_sweep::prepare(
                capture,
                &profiles,
                prefix,
                limits.max_total_profile_samples,
                stop,
            )?),
            Self::Ook(hz) => Analyzer::Ook(Box::new(ook_sweep::prepare(
                capture,
                hz,
                prefix,
                total,
                ook::DEFAULT_RETAINED_TRANSMISSIONS,
                stop,
            )?)),
            Self::Sensor(sensor, hz) => Analyzer::Sensor(
                sensor,
                Box::new(sensor_sweep::prepare(
                    capture,
                    sensor,
                    hz,
                    prefix,
                    total,
                    sensor.retained_frames(),
                    stop,
                )?),
            ),
            Self::Rs41Raster(bounds) => Analyzer::Rs41Raster(rs41_raster::Plan::prepare(
                capture,
                bounds,
                rs41_raster::Limits {
                    max_samples_per_dwell: prefix,
                    max_total_samples: Some(total),
                    max_channelized_samples: channelized,
                    max_frames: DEFAULT_RETAINED_FRAMES,
                },
                stop,
            )?),
        })
    }
}

impl Analyzer<'_> {
    pub(super) fn budget(&self) -> impl Iterator<Item = AnalyzerWork> {
        let (analyzer, work) = match self {
            Self::Aprs(plan) => ("aprs", plan.work()),
            Self::Channels(protocol, plan) => (protocol.report_key(), plan.work()),
            Self::DmrRaster(plan) => ("dmr_raster", plan.work()),
            Self::Adsb(plan) => ("adsb", plan.work()),
            Self::Lora(plan) => ("lora", plan.work()),
            Self::Lte(plan) => ("lte", plan.work()),
            Self::Nr(plan) => ("nr", plan.work()),
            Self::Rds(plan) => ("rds", plan.work()),
            Self::Morse(plan) => ("morse", plan.work()),
            Self::Ook(plan) => ("ook", plan.work()),
            Self::Sensor(sensor, plan) => (sensor.budget_name(), plan.work()),
            Self::Rs41Raster(plan) => ("rs41_raster", plan.work()),
        };
        let source = match self {
            Self::DmrRaster(plan) => Some(AnalyzerWork {
                analyzer: "dmr_raster_source",
                work: plan.source_work(),
            }),
            Self::Rs41Raster(plan) => Some(AnalyzerWork {
                analyzer: "rs41_raster_source",
                work: plan.source_work(),
            }),
            _ => None,
        };
        std::iter::once(AnalyzerWork { analyzer, work }).chain(source)
    }
}
