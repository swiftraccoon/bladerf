//! Recover SIB1-NB from fixed-schedule NPDSCH transmissions.
//!
//! Scheduling follows TS 36.213 Tables 16.4.1.3-3/4 and 16.4.1.5.2-1.
//! NPDSCH resource mapping and BCCH scrambling follow TS 36.211 §10.2.3.
//! DL-SCH convolutional coding and rate matching follow TS 36.212
//! §§5.1.3.2 and 5.1.4.2. The search combines the eight coded portions of
//! each repetition after per-repetition descrambling; it does not implement
//! DCI-scheduled NPDSCH.

use std::sync::atomic::{AtomicBool, Ordering};

use rustfft::num_complex::Complex32;
use serde::Serialize;

use super::npbch::{Broadcast, OperationMode, channel_estimates, diversity_pair};
use super::sib1::{self, Sib1Nb};
use super::{FRAME_SAMPLES, NsssMatcher, SUBFRAME_SAMPLES, symbol_useful_offsets};
use crate::dsp::gold;
use crate::lte::sib1::turbo;

const SYMBOLS_PER_SUBFRAME: usize = 14;
const TONES: usize = 12;
const PORTIONS_PER_TRANSPORT: usize = 8;
const SI_RNTI: u32 = 0xffff;
const CONVOLUTIONAL_GENERATORS: [usize; 3] = [0x6d, 0x4f, 0x57];
const CONVOLUTIONAL_COLUMN_PATTERN: [usize; 32] = [
    1, 17, 9, 25, 5, 21, 13, 29, 3, 19, 11, 27, 7, 23, 15, 31, 0, 16, 8, 24, 4, 20, 12, 28, 2, 18,
    10, 26, 6, 22, 14, 30,
];

/// Coverage state for the fixed SIB1-NB schedule in one finite dwell.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sib1Coverage {
    Decoded,
    WindowOutsideDwell,
    IncompleteRepetitions,
    DecodeFailed,
    UnsupportedScheduling,
}

/// SIB1-NB evidence recovered (or attempted) from NPDSCH.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Sib1Evidence {
    pub(crate) coverage: Sib1Coverage,
    pub(crate) scheduling_info_sib1: u8,
    pub(crate) transport_block_bits: usize,
    pub(crate) configured_repetitions: usize,
    pub(crate) combined_repetition_groups: usize,
    pub(crate) combined_subframes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sib1: Option<Sib1Nb>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Schedule {
    repetitions: usize,
    transport_block_bits: usize,
    first_frame_mod_256: usize,
    repetition_spacing_frames: usize,
}

fn schedule(scheduling_info_sib1: u8, cell_id: u16) -> Option<Schedule> {
    let index = usize::from(scheduling_info_sib1);
    if index >= 12 {
        return None;
    }
    let repetitions = [4, 8, 16][index % 3];
    let transport_block_bits = [208, 208, 208, 328, 328, 328, 440, 440, 440, 680, 680, 680][index];
    let first_frame_mod_256 = match repetitions {
        4 => usize::from(cell_id % 4) * 16,
        8 => usize::from(cell_id % 2) * 16,
        16 => usize::from(cell_id % 2),
        _ => unreachable!(),
    };
    Some(Schedule {
        repetitions,
        transport_block_bits,
        first_frame_mod_256,
        repetition_spacing_frames: 256 / repetitions,
    })
}

fn symbol_offsets() -> [usize; SYMBOLS_PER_SUBFRAME] {
    let block = symbol_useful_offsets();
    let mut offsets = [0; SYMBOLS_PER_SUBFRAME];
    offsets[0] = 10;
    offsets[1] = 147;
    offsets[2] = 284;
    for symbol in 3..SYMBOLS_PER_SUBFRAME {
        offsets[symbol] = 421 + block[symbol - 3];
    }
    offsets
}

fn crs_ports(broadcast: &Broadcast) -> usize {
    match broadcast.mib.operation_mode {
        OperationMode::InbandSamePci { .. } => usize::from(broadcast.antenna_ports),
        OperationMode::InbandDifferentPci {
            eutra_num_crs_ports_same_as_nrs,
            ..
        } => {
            if eutra_num_crs_ports_same_as_nrs {
                usize::from(broadcast.antenna_ports)
            } else {
                4
            }
        }
        OperationMode::Guardband { .. } | OperationMode::Standalone => 0,
    }
}

fn data_start_symbol(broadcast: &Broadcast) -> usize {
    match broadcast.mib.operation_mode {
        OperationMode::InbandSamePci { .. } | OperationMode::InbandDifferentPci { .. } => 3,
        OperationMode::Guardband { .. } | OperationMode::Standalone => 0,
    }
}

fn is_reserved(
    symbol: usize,
    tone: usize,
    cell_id: u16,
    antenna_ports: u8,
    crs_ports: usize,
) -> bool {
    let shift = usize::from(cell_id % 6);
    // Both ports together reserve a comb every three tones. With one
    // port the comb shifts by three on the second reference symbol.
    let comb = |ports: usize, offset: usize| match ports {
        0 => false,
        1 => tone % 6 == (shift + offset) % 6,
        _ => tone % 3 == shift % 3,
    };
    match symbol {
        5 | 12 => comb(usize::from(antenna_ports), 0),
        6 | 13 => comb(usize::from(antenna_ports), 3),
        0 | 7 => comb(crs_ports, 0),
        4 | 11 => comb(crs_ports, 3),
        1 | 8 => crs_ports == 4 && tone % 3 == shift % 3,
        _ => false,
    }
}

fn data_resources(cell_id: u16, broadcast: &Broadcast) -> Vec<(usize, usize)> {
    let start = data_start_symbol(broadcast);
    let ports = crs_ports(broadcast);
    let mut resources = Vec::new();
    for symbol in start..SYMBOLS_PER_SUBFRAME {
        for tone in 0..TONES {
            if !is_reserved(symbol, tone, cell_id, broadcast.antenna_ports, ports) {
                resources.push((symbol, tone));
            }
        }
    }
    resources
}

fn circular_buffer(code_bits: usize) -> Vec<Option<(usize, usize)>> {
    let rows = code_bits.div_ceil(32);
    let k_pi = rows * 32;
    let dummy = k_pi - code_bits;
    let mut circular = Vec::with_capacity(3 * k_pi);
    for stream in 0..3 {
        for &column in &CONVOLUTIONAL_COLUMN_PATTERN {
            for row in 0..rows {
                let padded = row * 32 + column;
                circular.push((padded >= dummy).then(|| (stream, padded - dummy)));
            }
        }
    }
    circular
}

fn parity_for_next_state(next_state: usize) -> usize {
    let mut parities = 0_usize;
    for (stream, generator) in CONVOLUTIONAL_GENERATORS.iter().enumerate() {
        parities |= ((next_state & generator).count_ones() as usize & 1) << stream;
    }
    parities
}

fn viterbi_tail_biting(mother: &[[f64; 3]]) -> Option<Vec<u8>> {
    if mother.is_empty() || mother.iter().flatten().any(|llr| !llr.is_finite()) {
        return None;
    }
    let mut best_global: Option<(f64, Vec<u8>)> = None;
    for initial_state in 0..64_usize {
        let mut metrics = [f64::NEG_INFINITY; 64];
        metrics[initial_state] = 0.0;
        let mut predecessors: Vec<[u8; 64]> = Vec::with_capacity(mother.len());
        for row in mother {
            let mut next_metrics = [f64::NEG_INFINITY; 64];
            let mut predecessor = [0_u8; 64];
            for next_state in 0..64 {
                let base = next_state >> 1;
                let parities = parity_for_next_state(next_state);
                for previous in [base, base | 32] {
                    let oldest_flip = if previous & 32 == 0 { 0 } else { 0b111 };
                    let outputs = parities ^ oldest_flip;
                    let branch: f64 = row
                        .iter()
                        .enumerate()
                        .map(|(stream, &llr)| {
                            if outputs & (1 << stream) == 0 {
                                llr
                            } else {
                                -llr
                            }
                        })
                        .sum();
                    let metric = metrics[previous] + branch;
                    if metric > next_metrics[next_state] {
                        next_metrics[next_state] = metric;
                        predecessor[next_state] = previous as u8;
                    }
                }
            }
            let peak = next_metrics
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            if peak.is_finite() {
                for metric in &mut next_metrics {
                    if metric.is_finite() {
                        *metric -= peak;
                    }
                }
            }
            metrics = next_metrics;
            predecessors.push(predecessor);
        }
        let metric = metrics[initial_state];
        if !metric.is_finite()
            || best_global
                .as_ref()
                .is_some_and(|(best_metric, _)| metric <= *best_metric)
        {
            continue;
        }
        let mut bits = vec![0_u8; mother.len()];
        let mut state = initial_state;
        for step in (0..mother.len()).rev() {
            bits[step] = (state & 1) as u8;
            state = usize::from(predecessors[step][state]);
        }
        if state == initial_state {
            best_global = Some((metric, bits));
        }
    }
    best_global.map(|(_, bits)| bits)
}

fn decode_transport(llrs: &[f32], transport_block_bits: usize) -> Option<Vec<u8>> {
    let code_bits = transport_block_bits.checked_add(24)?;
    if llrs.is_empty() || llrs.iter().any(|llr| !llr.is_finite()) {
        return None;
    }
    let circular = circular_buffer(code_bits);
    let mut mother = vec![[0.0_f64; 3]; code_bits];
    let mut selected = 0_usize;
    let mut position = 0_usize;
    while selected < llrs.len() {
        if let Some((stream, bit)) = circular[position % circular.len()] {
            mother[bit][stream] += f64::from(llrs[selected]);
            selected += 1;
        }
        position += 1;
    }
    let decoded = viterbi_tail_biting(&mother)?;
    let transport = decoded.get(..transport_block_bits)?;
    let received_crc = decoded
        .get(transport_block_bits..transport_block_bits + 24)?
        .iter()
        .fold(0_u32, |value, &bit| (value << 1) | u32::from(bit));
    if turbo::crc24a(transport) != received_crc {
        return None;
    }
    Some(
        transport
            .as_chunks::<8>()
            .0
            .iter()
            .map(|chunk| chunk.iter().fold(0_u8, |value, &bit| (value << 1) | bit))
            .collect(),
    )
}

fn demod_subframe(
    matcher: &mut NsssMatcher,
    input: &[Complex32],
    cell_id: u16,
    broadcast: &Broadcast,
    subframe_cp_start: usize,
    coded_offset: usize,
    repetition_start_sfn: u16,
) -> Option<Vec<f32>> {
    let offsets = symbol_offsets();
    let channels = channel_estimates(matcher, input, subframe_cp_start + offsets[3], cell_id, 4)?;
    let resources = data_resources(cell_id, broadcast);
    if resources.is_empty() || !resources.len().is_multiple_of(2) {
        return None;
    }
    let mut tones = Vec::with_capacity(SYMBOLS_PER_SUBFRAME);
    for offset in offsets {
        tones.push(matcher.tones(input, subframe_cp_start + offset)?);
    }
    let mut symbols = Vec::with_capacity(resources.len());
    if broadcast.antenna_ports == 1 {
        for &(symbol, tone) in &resources {
            let channel_row = symbol.saturating_sub(3);
            symbols.push(tones[symbol][tone] * channels[0][channel_row][tone].conj());
        }
    } else {
        let pairs: Vec<_> = resources
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let make = |&(symbol, tone): &(usize, usize)| {
                    let channel_row = symbol.saturating_sub(3);
                    super::npbch::Resource {
                        received: tones[symbol][tone],
                        channel: [
                            channels[0][channel_row][tone],
                            channels[1][channel_row][tone],
                        ],
                    }
                };
                diversity_pair(make(&pair[0]), make(&pair[1]))
            })
            .collect();
        symbols.extend(pairs.into_iter().flatten());
    }
    if symbols.len() != resources.len()
        || symbols
            .iter()
            .any(|symbol| !symbol.re.is_finite() || !symbol.im.is_finite())
    {
        return None;
    }
    let cinit =
        SI_RNTI * 32_768 + (u32::from(cell_id) + 1) * (u32::from(repetition_start_sfn % 61) + 1);
    let mut llrs: Vec<f32> = symbols
        .iter()
        .flat_map(|symbol| [symbol.re, symbol.im])
        .collect();
    let mut signs = gold(cinit).skip(coded_offset);
    for llr in &mut llrs {
        if signs.next()? == 1 {
            *llr = -*llr;
        }
    }
    Some(llrs)
}

/// Search the fixed FDD SIB1-NB schedule in subframe 4.
pub(super) fn search(
    input: &[Complex32],
    cell_id: u16,
    broadcast: &Broadcast,
    stop: &AtomicBool,
) -> Sib1Evidence {
    let scheduling_info_sib1 = broadcast.mib.scheduling_info_sib1;
    let Some(schedule) = schedule(scheduling_info_sib1, cell_id) else {
        return Sib1Evidence {
            coverage: Sib1Coverage::UnsupportedScheduling,
            scheduling_info_sib1,
            transport_block_bits: 0,
            configured_repetitions: 0,
            combined_repetition_groups: 0,
            combined_subframes: 0,
            sib1: None,
        };
    };
    let resources = data_resources(cell_id, broadcast);
    let bits_per_subframe = resources.len() * 2;
    if bits_per_subframe == 0 {
        return Sib1Evidence {
            coverage: Sib1Coverage::DecodeFailed,
            scheduling_info_sib1,
            transport_block_bits: schedule.transport_block_bits,
            configured_repetitions: schedule.repetitions,
            combined_repetition_groups: 0,
            combined_subframes: 0,
            sib1: None,
        };
    }
    let total_coded_bits = bits_per_subframe * PORTIONS_PER_TRANSPORT;
    let mut aggregate = vec![0.0_f32; total_coded_bits];
    let mut portions_seen = [false; PORTIONS_PER_TRANSPORT];
    let mut groups_seen = std::collections::BTreeSet::new();
    let mut combined_subframes = 0_usize;
    let mut matcher = NsssMatcher::new();

    let mut frame_start = broadcast.aligned_frame_start_channel_sample as i64;
    let mut sfn = i64::from(broadcast.system_frame_number_at_subblock);
    while frame_start > 0 {
        frame_start -= FRAME_SAMPLES as i64;
        sfn = (sfn + 1023) % 1024;
    }
    while frame_start < input.len() as i64 {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let period_position = sfn.rem_euclid(256) as usize;
        for repetition in 0..schedule.repetitions {
            let repetition_start =
                schedule.first_frame_mod_256 + repetition * schedule.repetition_spacing_frames;
            let relative = (period_position + 256 - repetition_start % 256) % 256;
            if relative >= 16 || !relative.is_multiple_of(2) {
                continue;
            }
            let portion = relative / 2;
            let subframe_start = frame_start + 4 * SUBFRAME_SAMPLES as i64;
            if subframe_start < 0 || subframe_start as usize + SUBFRAME_SAMPLES > input.len() {
                continue;
            }
            let repetition_start_sfn = (sfn - relative as i64).rem_euclid(1024) as u16;
            let Some(segment) = demod_subframe(
                &mut matcher,
                input,
                cell_id,
                broadcast,
                subframe_start as usize,
                portion * bits_per_subframe,
                repetition_start_sfn,
            ) else {
                continue;
            };
            if segment.len() != bits_per_subframe {
                continue;
            }
            for (aggregate_llr, llr) in aggregate
                .iter_mut()
                .skip(portion * bits_per_subframe)
                .zip(segment)
            {
                *aggregate_llr += llr;
            }
            portions_seen[portion] = true;
            let group_start_sfn = repetition_start_sfn;
            groups_seen.insert((group_start_sfn, repetition));
            combined_subframes += 1;
        }
        frame_start += FRAME_SAMPLES as i64;
        sfn = (sfn + 1) % 1024;
    }

    let coverage = if combined_subframes == 0 {
        Sib1Coverage::WindowOutsideDwell
    } else if portions_seen.iter().any(|seen| !seen) {
        Sib1Coverage::IncompleteRepetitions
    } else {
        Sib1Coverage::DecodeFailed
    };
    let decoded = if portions_seen.iter().all(|seen| *seen) {
        decode_transport(&aggregate, schedule.transport_block_bits)
            .and_then(|bytes| sib1::parse(&bytes))
    } else {
        None
    };
    Sib1Evidence {
        coverage: if decoded.is_some() {
            Sib1Coverage::Decoded
        } else {
            coverage
        },
        scheduling_info_sib1,
        transport_block_bits: schedule.transport_block_bits,
        configured_repetitions: schedule.repetitions,
        combined_repetition_groups: groups_seen.len(),
        combined_subframes,
        sib1: decoded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sib1_schedule_maps_repetitions_tbs_and_start_frames() {
        let first = schedule(0, 321).unwrap();
        assert_eq!(first.repetitions, 4);
        assert_eq!(first.transport_block_bits, 208);
        assert_eq!(first.first_frame_mod_256, 16);
        assert_eq!(first.repetition_spacing_frames, 64);

        let last = schedule(11, 321).unwrap();
        assert_eq!(last.repetitions, 16);
        assert_eq!(last.transport_block_bits, 680);
        assert_eq!(last.first_frame_mod_256, 1);
        assert_eq!(last.repetition_spacing_frames, 16);
        assert!(schedule(12, 321).is_none());
    }

    fn encode_transport_bits(bytes: &[u8], coded_bits_wanted: usize) -> Vec<u8> {
        let mut bits: Vec<u8> = bytes
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1))
            .collect();
        let crc = turbo::crc24a(&bits);
        for shift in (0..24).rev() {
            bits.push(((crc >> shift) & 1) as u8);
        }
        let generators = [
            [1_u8, 0, 1, 1, 0, 1, 1],
            [1, 1, 1, 1, 0, 0, 1],
            [1, 1, 1, 0, 1, 0, 1],
        ];
        let k = bits.len();
        let mut streams = [vec![0_u8; k], vec![0_u8; k], vec![0_u8; k]];
        for (index, &bit) in bits.iter().enumerate() {
            let register: [u8; 7] = std::array::from_fn(|tap| {
                if tap == 0 {
                    bit
                } else if index >= tap {
                    bits[index - tap]
                } else {
                    bits[k + index - tap]
                }
            });
            for (stream, generator) in generators.iter().enumerate() {
                streams[stream][index] = generator
                    .iter()
                    .zip(register)
                    .map(|(&tap, value)| tap & value)
                    .fold(0, |parity, value| parity ^ value);
            }
        }

        let pattern = [
            1, 17, 9, 25, 5, 21, 13, 29, 3, 19, 11, 27, 7, 23, 15, 31, 0, 16, 8, 24, 4, 20, 12, 28,
            2, 18, 10, 26, 6, 22, 14, 30,
        ];
        let rows = k.div_ceil(32);
        let k_pi = rows * 32;
        let dummy = k_pi - k;
        let mut circular = Vec::new();
        for stream in &streams {
            for &column in &pattern {
                for row in 0..rows {
                    let padded = row * 32 + column;
                    circular.push((padded >= dummy).then(|| stream[padded - dummy]));
                }
            }
        }
        let mut coded = Vec::with_capacity(coded_bits_wanted);
        let mut position = 0;
        while coded.len() < coded_bits_wanted {
            if let Some(bit) = circular[position % circular.len()] {
                coded.push(bit);
            }
            position += 1;
        }
        coded
    }

    fn encode_transport(bytes: &[u8], coded_bits_wanted: usize) -> Vec<f32> {
        encode_transport_bits(bytes, coded_bits_wanted)
            .into_iter()
            .map(|bit| if bit == 0 { 4.0 } else { -4.0 })
            .collect()
    }

    #[test]
    fn decodes_forward_encoded_convolutional_transport_block() {
        let bytes: Vec<u8> = (0_u8..26).map(|value| value.wrapping_mul(37)).collect();
        let llrs = encode_transport(&bytes, 1664);
        assert_eq!(decode_transport(&llrs, 208).unwrap(), bytes);
    }

    fn add_symbol(
        input: &mut [Complex32],
        useful_start: usize,
        prefix: usize,
        tones: &[Complex32; 12],
    ) {
        for (position, output) in input
            .iter_mut()
            .enumerate()
            .skip(useful_start - prefix)
            .take(prefix + 128)
        {
            let time = (position as f32 - useful_start as f32) / 128.0;
            let mut sample = Complex32::default();
            for (tone, &value) in tones.iter().enumerate() {
                let bin = tone as f32 - 6.0;
                sample += value * Complex32::from_polar(1.0, std::f32::consts::TAU * bin * time);
            }
            *output += sample;
        }
    }

    #[test]
    fn recovers_sib1_nb_from_srsran_npdsch_waveform() {
        use super::super::npbch::{Broadcast, MibNb, OperationMode};

        const CELL_ID: u16 = 321;
        let broadcast = Broadcast {
            antenna_ports: 1,
            subblock_index: 0,
            system_frame_number_at_subblock: 16,
            mib: MibNb {
                system_frame_number_msb: 0,
                hyper_sfn_lsb: 0,
                scheduling_info_sib1: 3,
                system_info_value_tag: 0,
                ab_enabled: false,
                operation_mode: OperationMode::InbandSamePci {
                    eutra_crs_sequence_info: 0,
                },
                additional_transmission_sib1: false,
                spare_bits: 0,
            },
            aligned_frame_start_channel_sample: 1000,
        };
        // Synthetic grid generated by srsRAN_4G:
        // https://github.com/srsran/srsRAN_4G/blob/cc8f48a78464c4f1ac70201073279296caa827fd/lib/src/phy/phch/npdsch.c
        // srsran_npdsch_encode_rnti and
        // srsran_refsignal_nrs_put_sf, one port, in-band same PCI 321,
        // SI-RNTI, BCCH scrambling, SFN 16, eight subframe-4 portions.
        // The 328-bit TB starts 640a50988498224682468acf158d46d550484760,
        // followed by zeros. Each row is a 12-tone OFDM symbol, low to high.
        let fixture = include_str!("fixtures/sib1-nb-grid.txt");
        let mut rows = fixture.lines();
        let frame_start = broadcast.aligned_frame_start_channel_sample;
        let mut input =
            vec![Complex32::default(); frame_start + 16 * FRAME_SAMPLES + SUBFRAME_SAMPLES];
        for portion in 0..PORTIONS_PER_TRANSPORT {
            let subframe_cp = frame_start + portion * 2 * FRAME_SAMPLES + 4 * SUBFRAME_SAMPLES;
            for (symbol, offset) in symbol_offsets().into_iter().enumerate() {
                let row = rows.next().unwrap().as_bytes();
                assert_eq!(row.len(), TONES);
                let tones = std::array::from_fn(|k| {
                    let (re, im) = match row[k] {
                        b'.' => (0.0, 0.0),
                        b'a' => (1.0, 1.0),
                        b'b' => (1.0, -1.0),
                        b'c' => (-1.0, 1.0),
                        b'd' => (-1.0, -1.0),
                        _ => panic!("invalid test symbol"),
                    };
                    Complex32::new(re, im) * std::f32::consts::FRAC_1_SQRT_2
                });
                add_symbol(
                    &mut input,
                    subframe_cp + offset,
                    if symbol % 7 == 0 { 10 } else { 9 },
                    &tones,
                );
            }
        }
        assert!(rows.next().is_none());

        let evidence = search(&input, CELL_ID, &broadcast, &AtomicBool::new(false));
        assert_eq!(evidence.coverage, Sib1Coverage::Decoded);
        assert_eq!(evidence.combined_subframes, 8);
        assert_eq!(evidence.combined_repetition_groups, 1);
        let sib1 = evidence.sib1.unwrap();
        assert_eq!(sib1.cell_identity, 0x123_4567);
        assert_eq!(sib1.tracking_area_code, 0x1234);
        assert_eq!(sib1.plmns[0].mcc, [3, 1, 0]);
    }
}
