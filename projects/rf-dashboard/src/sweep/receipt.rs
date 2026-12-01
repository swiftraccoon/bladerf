//! The sweep reports use channel attempts and single-channel dwells.

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::{Frame, Observation, RecordSink};
use crate::evidence::Preview;

pub(super) struct Lane {
    exposure: u64,
    count: u64,
    frames: Preview,
    retained_records: usize,
}

impl Lane {
    fn new(exposure: u64, count: u64) -> Self {
        Self {
            exposure,
            count,
            frames: Preview::default(),
            retained_records: 0,
        }
    }

    fn append<T: Observation>(
        &mut self,
        channel_hz: u64,
        records: Vec<Box<RawValue>>,
        tune: Option<&str>,
        emit: &mut RecordSink<'_>,
    ) -> Result<()> {
        self.retained_records += records.len();
        for raw in records {
            let record: T = serde_json::from_str(raw.get())?;
            self.observe(record.project(channel_hz)?, &raw, tune, emit)?;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        frame: Frame,
        raw: &RawValue,
        tune: Option<&str>,
        emit: &mut RecordSink<'_>,
    ) -> Result<()> {
        emit(&frame, raw, tune)?;
        self.frames.observe(&frame, &raw);
        Ok(())
    }

    pub(super) fn collect(
        self,
        name: &str,
        totals: &mut BTreeMap<String, u64>,
        groups: &mut Vec<Preview>,
    ) -> Result<()> {
        ensure!(
            self.exposure > 0 || self.count == 0,
            "{name} reports observations without replayed input"
        );
        ensure!(
            self.retained_records as u64 <= self.count,
            "{name} detail exceeds reported count"
        );
        if self.exposure > 0 {
            totals.insert(name.into(), self.count);
        }
        groups.push(self.frames);
        Ok(())
    }
}

#[derive(Deserialize)]
pub(super) struct FrameList {
    frames: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
pub(super) struct TransmissionList {
    transmissions: Vec<Box<RawValue>>,
}

pub(super) trait Records {
    fn into_records(self) -> Vec<Box<RawValue>>;
}

impl Records for FrameList {
    fn into_records(self) -> Vec<Box<RawValue>> {
        self.frames
    }
}

impl Records for TransmissionList {
    fn into_records(self) -> Vec<Box<RawValue>> {
        self.transmissions
    }
}

#[derive(Deserialize)]
struct Attempt {
    tune_directory: Option<String>,
    replay: FrameList,
}

#[derive(Deserialize)]
struct Channel {
    channel_frequency_hz: u64,
    attempts: Vec<Attempt>,
}

#[derive(Deserialize)]
pub(super) struct ChannelLane {
    decoded_samples: u64,
    validated_frames: u64,
    channels: Vec<Channel>,
}

impl ChannelLane {
    pub(super) fn project<T: Observation>(
        self,
        frequency_hz: u64,
        emit: &mut RecordSink<'_>,
    ) -> Result<Lane> {
        let mut lane = Lane::new(self.decoded_samples, self.validated_frames);
        for channel in self.channels {
            ensure!(
                channel.channel_frequency_hz == frequency_hz,
                "unexpected sweep channel"
            );
            for attempt in channel.attempts {
                lane.append::<T>(
                    frequency_hz,
                    attempt.replay.frames,
                    attempt.tune_directory.as_deref(),
                    emit,
                )?;
            }
        }
        Ok(lane)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    ShortDwell,
    Replayed,
}

#[derive(Deserialize)]
struct Dwell<T> {
    tune_directory: Option<String>,
    status: Status,
    replay: Option<T>,
}

#[derive(Deserialize)]
pub(super) struct DwellLane<T> {
    channel_frequency_hz: u64,
    replayed_dwells: u64,
    #[serde(alias = "validated_frame_copies")]
    validated_frames: u64,
    dwells: Vec<Dwell<T>>,
}

impl<R: Records> DwellLane<R> {
    pub(super) fn project<T: Observation>(
        self,
        frequency_hz: u64,
        emit: &mut RecordSink<'_>,
    ) -> Result<Lane> {
        ensure!(
            self.channel_frequency_hz == frequency_hz,
            "unexpected dwell channel"
        );
        let mut lane = Lane::new(self.replayed_dwells, self.validated_frames);
        let mut replayed = 0;
        for dwell in self.dwells {
            match (dwell.status, dwell.replay) {
                (Status::Replayed, Some(replay)) => {
                    replayed += 1;
                    lane.append::<T>(
                        frequency_hz,
                        replay.into_records(),
                        dwell.tune_directory.as_deref(),
                        emit,
                    )?;
                }
                (Status::ShortDwell, None) => {}
                _ => anyhow::bail!("inconsistent dwell status and replay"),
            }
        }
        ensure!(replayed == self.replayed_dwells, "dwell count mismatch");
        Ok(lane)
    }
}
