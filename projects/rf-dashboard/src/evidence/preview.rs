//! Select bounded live examples from every decoder before publishing a report.

use serde::Serialize;

use super::{FRAME_LIMIT, Frame, record_detail};

struct Sample {
    /// Zero for the first retained example of a kind, one for the second, etc.
    occurrence: usize,
    frame: Frame,
}

#[derive(Default)]
pub(crate) struct Preview {
    samples: Vec<Sample>,
}

impl Preview {
    /// Prefer a first example of a transmission type over another duplicate.
    /// Equal priorities retain the earliest observations in decoder order.
    pub(crate) fn observe(&mut self, frame: &Frame, fields: &impl Serialize) {
        let occurrence = self
            .samples
            .iter()
            .rev()
            .find(|sample| sample.frame.kind == frame.kind)
            .map_or(0, |sample| sample.occurrence + 1);
        if self.samples.len() == FRAME_LIMIT {
            let Some(index) = self
                .lowest_priority()
                .filter(|&index| self.samples[index].occurrence > occurrence)
            else {
                return;
            };
            self.samples.remove(index);
        }
        let mut frame = frame.clone();
        frame.detail = record_detail(fields);
        self.samples.push(Sample { occurrence, frame });
    }

    fn lowest_priority(&self) -> Option<usize> {
        // max_by_key chooses the last of tied entries. Removing that entry
        // keeps the indices of earlier occurrences of its kind consecutive.
        self.samples
            .iter()
            .enumerate()
            .max_by_key(|(_, sample)| sample.occurrence)
            .map(|(index, _)| index)
    }

    fn into_frames(mut self, quota: usize) -> impl Iterator<Item = Frame> {
        while self.samples.len() > quota
            && let Some(index) = self.lowest_priority()
        {
            self.samples.remove(index);
        }
        self.samples.into_iter().map(|sample| sample.frame)
    }
}

/// Allocate round-robin seats to decoder lanes, then choose diverse records
/// within each lane's share. Published rows keep their original per-lane order.
pub(crate) fn sample_lanes(lanes: Vec<Preview>) -> Vec<Frame> {
    let mut quotas = vec![0; lanes.len()];
    let mut assigned = 0;
    let rounds = lanes
        .iter()
        .map(|lane| lane.samples.len())
        .max()
        .unwrap_or(0);
    'rounds: for round in 0..rounds {
        for (lane, quota) in lanes.iter().zip(&mut quotas) {
            if round < lane.samples.len() {
                *quota += 1;
                assigned += 1;
                if assigned == FRAME_LIMIT {
                    break 'rounds;
                }
            }
        }
    }
    let mut lanes: Vec<_> = lanes
        .into_iter()
        .zip(quotas)
        .map(|(lane, quota)| lane.into_frames(quota))
        .collect();
    let mut result = Vec::with_capacity(assigned);
    while result.len() < assigned {
        result.extend(lanes.iter_mut().filter_map(Iterator::next));
    }
    result
}
