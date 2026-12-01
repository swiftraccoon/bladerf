//! LTE SystemInformationBlockType1 recovery from confirmed MIB cells.
//!
//! The grid extractor works directly on fractional-window tone extraction
//! at the input sample rate, so wider carriers reuse the same chain. Control and data
//! procedures follow TS 36.211 §§6.7-6.9, TS 36.212 §§5.1/5.3, and
//! TS 36.213 §§7.1.6.3/7.1.7.

pub(super) mod turbo;
pub(super) mod uper;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

use rustfft::num_complex::Complex32;

use super::si;
use crate::dsp::gold;

const TS_PER_SECOND: f64 = 30_720_000.0;

fn cp_lengths_ts(extended_cp: bool) -> Vec<usize> {
    if extended_cp {
        vec![512; 12]
    } else {
        vec![
            160, 144, 144, 144, 144, 144, 144, 160, 144, 144, 144, 144, 144, 144,
        ]
    }
}

/// Useful-symbol starts in Ts units relative to the first useful sample.
fn symbol_useful_offsets_ts(extended_cp: bool) -> Vec<usize> {
    let cps = cp_lengths_ts(extended_cp);
    let mut offsets = Vec::with_capacity(cps.len());
    let mut position = 0;
    for (index, &cp) in cps.iter().enumerate() {
        offsets.push(position);
        let next_cp = cps.get(index + 1).copied().unwrap_or(cp);
        position += 2048 + next_cp;
    }
    offsets
}

fn sample_at(iq: &[Complex32], position: f64) -> Option<Complex32> {
    if position < 0.0 {
        return None;
    }
    let index = position.floor() as usize;
    let fraction = (position - index as f64) as f32;
    let first = iq.get(index)?;
    if fraction == 0.0 {
        return Some(*first);
    }
    let second = iq.get(index + 1)?;
    Some(*first * (1.0 - fraction) + *second * fraction)
}

fn estimate_carrier_offset(
    iq: &[Complex32],
    sample_rate_hz: f32,
    subframe_useful_start: f64,
    extended_cp: bool,
) -> Option<f32> {
    let ts_samples = f64::from(sample_rate_hz) / TS_PER_SECOND;
    let cps = cp_lengths_ts(extended_cp);
    let offsets = symbol_useful_offsets_ts(extended_cp);
    let mut correlation = Complex32::default();
    for (&offset, &cp) in offsets.iter().zip(&cps) {
        let useful = subframe_useful_start + offset as f64 * ts_samples;
        let cp_samples = cp as f64 * ts_samples;
        let duration = 2048.0 * ts_samples;
        let advance = 48.0 * ts_samples;
        let mut step = advance;
        while step < cp_samples - 1.0 {
            let first = sample_at(iq, useful - cp_samples + step)?;
            let second = sample_at(iq, useful + duration - cp_samples + step)?;
            if first.is_finite() && second.is_finite() {
                correlation += first.conj() * second;
            }
            step += 16.0 * ts_samples;
        }
    }
    let magnitude = correlation.norm();
    (magnitude.is_finite() && magnitude > 0.0)
        .then(|| correlation.arg() * 15_000.0 / std::f32::consts::TAU)
}

pub(super) struct Grid {
    symbols: Vec<Vec<Complex32>>,
    channels: Vec<[Vec<Complex32>; 4]>,
}

fn extract_symbol(
    iq: &[Complex32],
    sample_rate_hz: f32,
    first_tone_hz: f64,
    useful_start: f64,
    tone_count: usize,
    cfo_hz: f32,
) -> Option<Vec<Complex32>> {
    let duration = f64::from(sample_rate_hz) / 15_000.0;
    let end = useful_start + duration;
    if useful_start < 0.0 {
        return None;
    }
    let first = useful_start.floor() as usize;
    let last = end.ceil() as usize;
    let samples = iq.get(first..last)?;
    let mut weighted: Vec<Complex32> = samples.to_vec();
    if weighted.iter().any(|sample| !sample.is_finite()) {
        return None;
    }
    *weighted.first_mut()? *= (first as f64 + 1.0 - useful_start) as f32;
    *weighted.last_mut()? *= (end - (last - 1) as f64) as f32;
    // Remove the measured carrier offset so tone phases are referenced to
    // the useful-symbol start.
    for (index, sample) in weighted.iter_mut().enumerate() {
        let position = first as f64 + index as f64 - useful_start;
        let phase =
            -2.0 * std::f64::consts::PI * f64::from(cfo_hz) * position / f64::from(sample_rate_hz);
        *sample *= Complex32::from_polar(1.0, phase as f32);
    }
    Some(
        (0..tone_count)
            .map(|tone| {
                // The LTE downlink leaves its carrier-center FFT bin empty.
                let bin = tone + usize::from(tone >= tone_count / 2);
                let frequency = first_tone_hz + 15_000.0 * bin as f64;
                let step = Complex32::from_polar(
                    1.0,
                    (-2.0 * std::f64::consts::PI * frequency / f64::from(sample_rate_hz)) as f32,
                );
                let mut oscillator = Complex32::from_polar(
                    1.0,
                    (-2.0 * std::f64::consts::PI * frequency * (first as f64 - useful_start)
                        / f64::from(sample_rate_hz)) as f32,
                );
                let mut sum = Complex32::default();
                for &sample in &weighted {
                    sum += oscillator * sample;
                    oscillator *= step;
                }
                sum / duration as f32
            })
            .collect(),
    )
}

fn crs_references(
    pci: u16,
    slot: usize,
    symbol: usize,
    extended_cp: bool,
    resource_blocks: usize,
) -> Vec<Complex32> {
    let pci = u32::from(pci);
    let n_cp = u32::from(!extended_cp);
    let seed = 1024 * (7 * (slot + 1) + symbol + 1) as u32 * (2 * pci + 1) + 2 * pci + n_cp;
    let mut sequence = gold(seed).skip(2 * (110 - resource_blocks));
    (0..2 * resource_blocks)
        .map(|_| {
            let re = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
            let im = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
            Complex32::new(re, im) * std::f32::consts::FRAC_1_SQRT_2
        })
        .collect()
}

fn interpolate_frequency(
    positions: &[usize],
    samples: &[Complex32],
    tone_count: usize,
) -> Vec<Complex32> {
    let phase_step = |left: usize, right: usize| {
        (samples[left].conj() * samples[right]).arg() / (positions[right] - positions[left]) as f32
    };
    (0..tone_count)
        .map(|tone| {
            if tone <= positions[0] {
                samples[0]
                    * Complex32::from_polar(
                        1.0,
                        phase_step(0, 1) * (tone as f32 - positions[0] as f32),
                    )
            } else if tone >= *positions.last().unwrap() {
                let last = positions.len() - 1;
                samples[last]
                    * Complex32::from_polar(
                        1.0,
                        phase_step(last - 1, last) * (tone as f32 - positions[last] as f32),
                    )
            } else {
                let upper = positions
                    .iter()
                    .position(|&position| tone <= position)
                    .unwrap_or(positions.len() - 1);
                let lower = upper - 1;
                let weight =
                    (tone - positions[lower]) as f32 / (positions[upper] - positions[lower]) as f32;
                samples[lower] * (1.0 - weight) + samples[upper] * weight
            }
        })
        .collect()
}

fn pilot_symbols(port: usize, extended_cp: bool) -> Vec<usize> {
    if extended_cp {
        if port < 2 {
            vec![0, 3, 6, 9]
        } else {
            vec![1, 7]
        }
    } else if port < 2 {
        vec![0, 4, 7, 11]
    } else {
        vec![1, 8]
    }
}

fn channel_estimates(
    symbols: &[Vec<Complex32>],
    pci: u16,
    subframe_index: usize,
    extended_cp: bool,
    resource_blocks: usize,
) -> Vec<[Vec<Complex32>; 4]> {
    let shift = usize::from(pci % 6);
    let tone_count = resource_blocks * 12;
    let symbols_per_slot = symbols.len() / 2;
    let mut per_port: Vec<Vec<Vec<Complex32>>> = Vec::with_capacity(4);
    for port in 0..4 {
        let pilots = pilot_symbols(port, extended_cp);
        let mut pilot_channels: Vec<Vec<Complex32>> = Vec::with_capacity(pilots.len());
        for (occurrence, &symbol) in pilots.iter().enumerate() {
            let slot = subframe_index * 2 + symbol / symbols_per_slot;
            let within_slot = symbol % symbols_per_slot;
            let references = crs_references(pci, slot, within_slot, extended_cp, resource_blocks);
            let v = match (port, occurrence % 2) {
                (0, 0) | (1, 1) | (2, 0) | (3, 1) => 0,
                _ => 3,
            };
            let positions: Vec<usize> = (0..2 * resource_blocks)
                .map(|index| (v + shift) % 6 + 6 * index)
                .collect();
            let samples: Vec<Complex32> = positions
                .iter()
                .zip(&references)
                .map(|(&tone, reference)| symbols[symbol][tone] * reference.conj())
                .collect();
            pilot_channels.push(interpolate_frequency(&positions, &samples, tone_count));
        }
        let channels: Vec<Vec<Complex32>> = (0..symbols.len())
            .map(|symbol| {
                if symbol <= pilots[0] {
                    pilot_channels[0].clone()
                } else if symbol >= *pilots.last().unwrap() {
                    pilot_channels.last().unwrap().clone()
                } else {
                    let upper = pilots
                        .iter()
                        .position(|&pilot| symbol <= pilot)
                        .unwrap_or(pilots.len() - 1);
                    let lower = upper - 1;
                    let weight =
                        (symbol - pilots[lower]) as f32 / (pilots[upper] - pilots[lower]) as f32;
                    (0..tone_count)
                        .map(|tone| {
                            pilot_channels[lower][tone] * (1.0 - weight)
                                + pilot_channels[upper][tone] * weight
                        })
                        .collect()
                }
            })
            .collect();
        per_port.push(channels);
    }
    (0..symbols.len())
        .map(|symbol| std::array::from_fn(|port| per_port[port][symbol].clone()))
        .collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
fn subframe_grid(
    iq: &[Complex32],
    sample_rate_hz: f32,
    first_tone_hz: f64,
    subframe_useful_start: f64,
    pci: u16,
    subframe_index: usize,
    extended_cp: bool,
    resource_blocks: usize,
) -> Option<Grid> {
    let half_sample_rate_hz = f64::from(sample_rate_hz) / 2.0;
    let last_tone_hz = first_tone_hz + 15_000.0 * (resource_blocks * 12) as f64;
    if first_tone_hz < -half_sample_rate_hz || last_tone_hz >= half_sample_rate_hz {
        return None;
    }
    let ts_samples = f64::from(sample_rate_hz) / TS_PER_SECOND;
    let offsets = symbol_useful_offsets_ts(extended_cp);
    let cfo_hz = estimate_carrier_offset(iq, sample_rate_hz, subframe_useful_start, extended_cp)?;
    let tone_count = resource_blocks * 12;
    let mut symbols = Vec::with_capacity(offsets.len());
    for &offset in &offsets {
        symbols.push(extract_symbol(
            iq,
            sample_rate_hz,
            first_tone_hz,
            subframe_useful_start + offset as f64 * ts_samples,
            tone_count,
            cfo_hz,
        )?);
    }
    let channels = channel_estimates(&symbols, pci, subframe_index, extended_cp, resource_blocks);
    Some(Grid { symbols, channels })
}

#[derive(Clone, Copy)]
struct Resource {
    received: Complex32,
    channel: [Complex32; 4],
}

fn diversity_pair(
    first: Resource,
    second: Resource,
    first_port: usize,
    second_port: usize,
) -> [Complex32; 2] {
    let a0 = first.channel[first_port];
    let b0 = first.channel[second_port];
    let a1 = second.channel[first_port].conj();
    let b1 = second.channel[second_port].conj();
    let determinant = (a0 * a1 + b0 * b1).conj();
    let first_noise = a1.norm_sqr() + b0.norm_sqr();
    let second_noise = a0.norm_sqr() + b1.norm_sqr();
    let second_received = second.received.conj();
    let x0 = (first.received * a1 + second_received * b0) * determinant;
    let x1_conj = (second_received * a0 - first.received * b1) * determinant;
    [
        x0 / first_noise.max(f32::MIN_POSITIVE),
        x1_conj.conj() / second_noise.max(f32::MIN_POSITIVE),
    ]
}

fn equalize(resources: &[Resource], antenna_ports: u8) -> Vec<Complex32> {
    match antenna_ports {
        1 => resources
            .iter()
            .map(|resource| resource.received * resource.channel[0].conj())
            .collect(),
        2 => resources
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pair| diversity_pair(pair[0], pair[1], 0, 1))
            .collect(),
        _ => resources
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|group| {
                let [a, b] = diversity_pair(group[0], group[1], 0, 2);
                let [c, d] = diversity_pair(group[2], group[3], 1, 3);
                [a, b, c, d]
            })
            .collect(),
    }
}

fn symbols_to_llrs(symbols: &[Complex32]) -> Vec<f32> {
    symbols
        .iter()
        .flat_map(|symbol| [symbol.re, symbol.im])
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Reg {
    symbol: usize,
    base: usize,
    tones: [usize; 4],
}

// For PCFICH/PDCCH a one-port cell reserves the two-port CRS positions
// in a six-tone REG (TS 36.211 §6.2.4). Symbol 1 has three four-tone
// REGs per PRB unless four ports actually occupy it.
fn regs_in_symbol(
    symbol: usize,
    shift: usize,
    extended_cp: bool,
    tone_count: usize,
    antenna_ports: u8,
) -> Vec<Reg> {
    let with_crs =
        symbol == 0 || (symbol == 1 && antenna_ports == 4) || (symbol == 3 && extended_cp);
    let (width, offsets) = if with_crs {
        (6, [[1, 2, 4, 5], [0, 2, 3, 5], [0, 1, 3, 4]][shift % 3])
    } else {
        (4, [0, 1, 2, 3])
    };
    (0..tone_count)
        .step_by(width)
        .map(|base| Reg {
            symbol,
            base,
            tones: offsets.map(|offset| base + offset),
        })
        .collect()
}

fn all_regs(
    control_symbols: usize,
    shift: usize,
    extended_cp: bool,
    tone_count: usize,
    antenna_ports: u8,
) -> Vec<Reg> {
    let mut regs: Vec<Reg> = (0..control_symbols)
        .flat_map(|symbol| regs_in_symbol(symbol, shift, extended_cp, tone_count, antenna_ports))
        .collect();
    regs.sort_unstable_by_key(|reg| (reg.base, reg.symbol));
    regs
}

fn reg_resources(grid: &Grid, reg: Reg) -> [Resource; 4] {
    reg.tones.map(|tone| Resource {
        received: grid.symbols[reg.symbol][tone],
        channel: std::array::from_fn(|port| grid.channels[reg.symbol][port][tone]),
    })
}

fn pcfich_regs(
    pci: u16,
    shift: usize,
    extended_cp: bool,
    resource_blocks: usize,
) -> Option<[Reg; 4]> {
    let tone_count = resource_blocks * 12;
    let symbol_regs = regs_in_symbol(0, shift, extended_cp, tone_count, 2);
    let k_hat = 6 * (usize::from(pci) % (2 * resource_blocks));
    let mut regs = [symbol_regs[0]; 4];
    for (index, reg) in regs.iter_mut().enumerate() {
        let k = (k_hat + (index * resource_blocks / 2) * 6) % tone_count;
        *reg = *symbol_regs.iter().find(|candidate| candidate.base == k)?;
    }
    Some(regs)
}

const CFI_CODEWORDS: [[u8; 32]; 3] = [
    [
        0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1,
        0, 1,
    ],
    [
        1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1,
        1, 0,
    ],
    [
        1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0,
        1, 1,
    ],
];

fn decode_pcfich(
    grid: &Grid,
    pci: u16,
    antenna_ports: u8,
    subframe_index: usize,
    extended_cp: bool,
    resource_blocks: usize,
) -> Option<usize> {
    let shift = usize::from(pci % 6);
    let regs = pcfich_regs(pci, shift, extended_cp, resource_blocks)?;
    let resources: Vec<Resource> = regs
        .iter()
        .flat_map(|&reg| reg_resources(grid, reg))
        .collect();
    let mut llrs = symbols_to_llrs(&equalize(&resources, antenna_ports));
    if llrs.len() != 32 {
        return None;
    }
    let seed = ((subframe_index + 1) as u32) * (2 * u32::from(pci) + 1) * 512 + u32::from(pci);
    for (llr, bit) in llrs.iter_mut().zip(gold(seed)) {
        if bit == 1 {
            *llr = -*llr;
        }
    }
    let (index, _) = CFI_CODEWORDS
        .iter()
        .enumerate()
        .map(|(index, codeword)| {
            let score: f32 = llrs
                .iter()
                .zip(codeword)
                .map(|(&llr, &bit)| if bit == 0 { llr } else { -llr })
                .sum();
            (index, score)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    // CFI values 1..3 map to CFI+1 symbols at <=10 RB, else CFI symbols.
    Some(if resource_blocks <= 10 {
        index + 2
    } else {
        index + 1
    })
}

pub(super) fn phich_groups(resource_blocks: usize, phich_resource: u8, extended_cp: bool) -> usize {
    // Ng numerator/denominator for resources 1/6, 1/2, 1, 2.
    let (numerator, denominator) = match phich_resource {
        0 => (1, 6),
        1 => (1, 2),
        2 => (1, 1),
        _ => (2, 1),
    };
    let groups = (numerator * resource_blocks).div_ceil(8 * denominator);
    if extended_cp { 2 * groups } else { groups }
}

fn phich_regs(
    pci: u16,
    antenna_ports: u8,
    extended_cp: bool,
    groups: usize,
    phich_extended_duration: bool,
    pcfich: &[Reg; 4],
    resource_blocks: usize,
) -> Vec<Reg> {
    let grid_tone_count = resource_blocks * 12;
    let mapping_units = if extended_cp { groups / 2 } else { groups };
    // For each symbol 0..2, REGs not assigned to PCFICH in frequency order.
    let available: Vec<Vec<Reg>> = (0..3)
        .map(|symbol| {
            regs_in_symbol(
                symbol,
                usize::from(pci % 6),
                extended_cp,
                grid_tone_count,
                antenna_ports,
            )
            .into_iter()
            .filter(|reg| symbol != 0 || !pcfich.contains(reg))
            .collect()
        })
        .collect();
    let mut assigned = Vec::with_capacity(mapping_units * 3);
    for unit in 0..mapping_units {
        for i in 0..3 {
            let symbol = if phich_extended_duration { i } else { 0 };
            let n_li = available[symbol].len();
            if n_li == 0 {
                continue;
            }
            let n0 = available[0].len();
            let ni = ((usize::from(pci) * n_li / n0) + unit + i * n_li / 3) % n_li;
            assigned.push(available[symbol][ni]);
        }
    }
    assigned
}

fn deinterleave_quadruplets<T: Copy>(physical: &[T], pci: u16) -> Vec<T> {
    const PERMUTED_COLUMNS: [usize; 32] = [
        1, 17, 9, 25, 5, 21, 13, 29, 3, 19, 11, 27, 7, 23, 15, 31, 0, 16, 8, 24, 4, 20, 12, 28, 2,
        18, 10, 26, 6, 22, 14, 30,
    ];
    let count = physical.len();
    if count == 0 {
        return Vec::new();
    }
    // Undo cyclic shift: physical[t] = w[(t + Nid) mod count].
    let shift = usize::from(pci) % count;
    let w: Vec<T> = (0..count)
        .map(|index| physical[(index + count - shift) % count])
        .collect();
    // Invert the block interleaver: w was read column-wise from a permuted
    // matrix whose first `dummy` row-major cells were placeholders.
    let rows = count.div_ceil(32);
    let dummy = rows * 32 - count;
    let mut matrix: Vec<Option<T>> = vec![None; rows * 32];
    let mut sequence = w.iter();
    for &column in &PERMUTED_COLUMNS {
        for row in 0..rows {
            let position = row * 32 + column;
            if position >= dummy {
                matrix[position] = sequence.next().copied();
            }
        }
    }
    matrix.into_iter().flatten().collect()
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Dci1c {
    resource_block_start: usize,
    resource_block_length: usize,
    second_gap: bool,
    mcs: u8,
    transport_block_bits: usize,
    aggregation: usize,
    pub(super) first_cce: usize,
}

const FORMAT_1C_TBS: [usize; 32] = [
    40, 56, 72, 120, 136, 144, 176, 208, 224, 256, 280, 296, 328, 336, 392, 488, 552, 600, 632,
    696, 776, 840, 904, 1000, 1064, 1128, 1224, 1288, 1384, 1480, 1608, 1736,
];

// TS 36.211 Table 6.2.3.2-1 and §6.2.3.2. Gap 2 uses multiple
// independent interleavers of 2*N_gap virtual resource blocks.
fn distributed_gap(resource_blocks: usize, second: bool) -> usize {
    match resource_blocks {
        6..=10 => resource_blocks.div_ceil(2),
        11 => 4,
        12..=19 => 8,
        20..=26 => 12,
        27..=44 => 18,
        50..=63 if second => 9,
        45..=63 => 27,
        64..=110 if second => 16,
        64..=79 => 32,
        _ => 48,
    }
}

fn virtual_blocks(resource_blocks: usize, second_gap: bool) -> usize {
    let gap = distributed_gap(resource_blocks, second_gap);
    if second_gap {
        resource_blocks / (2 * gap) * (2 * gap)
    } else {
        2 * gap.min(resource_blocks - gap)
    }
}

fn dci1c_payload_bits(resource_blocks: usize) -> usize {
    let step = if resource_blocks < 50 { 2 } else { 4 };
    // Field width always uses gap 1 even if the grant selects gap 2.
    let units = virtual_blocks(resource_blocks, false) / step;
    let combinations = units * (units + 1) / 2;
    let assignment_bits = usize::BITS as usize - (combinations - 1).leading_zeros() as usize;
    usize::from(resource_blocks >= 50) + assignment_bits + 5
}

fn decode_riv(riv: usize, units: usize) -> Option<(usize, usize)> {
    // Returns (start_unit, length_units) by inverting the type-2 RIV rules.
    for length in 1..=units {
        for start in 0..=(units - length) {
            let candidate = if length - 1 <= units / 2 {
                units * (length - 1) + start
            } else {
                units * (units - length + 1) + (units - 1 - start)
            };
            if candidate == riv {
                return Some((start, length));
            }
        }
    }
    None
}

#[expect(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
fn decode_pdcch(
    grid: &Grid,
    pci: u16,
    antenna_ports: u8,
    subframe_index: usize,
    extended_cp: bool,
    phich_group_count: usize,
    phich_extended_duration: bool,
    resource_blocks: usize,
    rntis: &[u16],
) -> Option<(usize, Vec<(Dci1c, u16)>)> {
    let tone_count = resource_blocks * 12;
    let shift = usize::from(pci % 6);
    let control_symbols = decode_pcfich(
        grid,
        pci,
        antenna_ports,
        subframe_index,
        extended_cp,
        resource_blocks,
    )?;
    let pcfich = pcfich_regs(pci, shift, extended_cp, resource_blocks)?;
    let phich = phich_regs(
        pci,
        antenna_ports,
        extended_cp,
        phich_group_count,
        phich_extended_duration,
        &pcfich,
        resource_blocks,
    );
    let physical_regs: Vec<Reg> = all_regs(
        control_symbols,
        shift,
        extended_cp,
        tone_count,
        antenna_ports,
    )
    .into_iter()
    .filter(|reg| !pcfich.contains(reg) && !phich.contains(reg))
    .collect();
    let quadruplets: Vec<[Resource; 4]> = physical_regs
        .iter()
        .map(|&reg| reg_resources(grid, reg))
        .collect();
    let deinterleaved = deinterleave_quadruplets(&quadruplets, pci);
    let resources: Vec<Resource> = deinterleaved.into_iter().flatten().collect();
    let mut llrs = symbols_to_llrs(&equalize(&resources, antenna_ports));
    let seed = (subframe_index as u32) * 512 + u32::from(pci);
    for (llr, bit) in llrs.iter_mut().zip(gold(seed)) {
        if bit == 1 {
            *llr = -*llr;
        }
    }
    // The common search space occupies at most the first 16 CCEs (TS 36.213 §9.1.1).
    let cce_count = (physical_regs.len() / 9).min(16);
    if cce_count < 4 {
        return None;
    }
    let mut grants = Vec::new();
    let payload_bits = dci1c_payload_bits(resource_blocks);
    let input_bits = payload_bits + 16;
    for aggregation in [4_usize, 8] {
        if aggregation > cce_count {
            continue;
        }
        for first_cce in (0..=cce_count - aggregation).step_by(aggregation) {
            let begin = first_cce * 72;
            let end = begin + aggregation * 72;
            let Some(candidate) = llrs.get(begin..end) else {
                continue;
            };
            let Some(bits) =
                super::pbch::bch::decode_convolutional_rate_matched(candidate, input_bits)
            else {
                continue;
            };
            let (payload, received_crc) = bits.split_at(payload_bits);
            let received_crc = received_crc
                .iter()
                .fold(0_u16, |value, &bit| (value << 1) | u16::from(bit));
            let rnti = super::pbch::bch::crc16_value(payload) ^ received_crc;
            if rntis.contains(&rnti)
                && let Some(dci) = parse_dci1c(payload, resource_blocks, aggregation, first_cce)
            {
                grants.push((dci, rnti));
            }
        }
    }
    Some((control_symbols, grants))
}

fn distributed_prb(vrb: usize, slot: usize, resource_blocks: usize, second_gap: bool) -> usize {
    let gap = distributed_gap(resource_blocks, second_gap);
    let n_vrb = if second_gap {
        2 * gap
    } else {
        virtual_blocks(resource_blocks, false)
    };
    let p = match resource_blocks {
        ..=10 => 1,
        11..=26 => 2,
        27..=63 => 3,
        _ => 4,
    };
    let n_row = n_vrb.div_ceil(4 * p) * p;
    let n_null = 4 * n_row - n_vrb;
    let tilde = vrb % n_vrb;
    let unit = n_vrb * (vrb / n_vrb);
    let n_prime = 2 * n_row * (tilde % 2) + tilde / 2 + unit;
    let n_second = n_row * (tilde % 4) + tilde / 4 + unit;
    let even = if n_null != 0 && tilde >= n_vrb - n_null && tilde % 2 == 1 {
        n_prime - n_row
    } else if n_null != 0 && tilde >= n_vrb - n_null && tilde.is_multiple_of(2) {
        n_prime - n_row + n_null / 2
    } else if n_null != 0 && tilde < n_vrb - n_null && tilde % 4 >= 2 {
        n_second - n_null / 2
    } else {
        n_second
    };
    let tilde_prb = if slot.is_multiple_of(2) {
        even
    } else {
        (even + n_vrb / 2) % n_vrb + unit
    };
    if tilde_prb < n_vrb / 2 {
        tilde_prb
    } else {
        tilde_prb + gap - n_vrb / 2
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
fn pdsch_llrs(
    grid: &Grid,
    pci: u16,
    antenna_ports: u8,
    subframe_index: usize,
    duplex_tdd: bool,
    control_symbols: usize,
    dci: &Dci1c,
    resource_blocks: usize,
    rnti: u16,
) -> Vec<f32> {
    let tone_count = grid.symbols.first().map_or(0, Vec::len);
    let shift = usize::from(pci % 6);
    let symbols_per_slot = grid.symbols.len() / 2;
    // Physical RBs used in each slot under distributed VRB mapping.
    let slot_prbs: [Vec<bool>; 2] = std::array::from_fn(|slot| {
        let mut allocated = vec![false; resource_blocks];
        for vrb in dci.resource_block_start..dci.resource_block_start + dci.resource_block_length {
            allocated[distributed_prb(vrb, slot, resource_blocks, dci.second_gap)] = true;
        }
        allocated
    });
    let mut resources = Vec::new();
    // TS 36.211 §§6.3.5, 6.10: fill each symbol in increasing subcarrier order.
    for symbol in control_symbols..grid.symbols.len() {
        let slot = symbol / symbols_per_slot;
        let l = symbol % symbols_per_slot;
        let long_crs = l == 0 || l == symbols_per_slot - 3;
        let four_port_crs = antenna_ports == 4 && l == 1;
        let sync_symbol = if duplex_tdd {
            (subframe_index.is_multiple_of(5) && symbol + 1 == 2 * symbols_per_slot)
                || (subframe_index % 5 == 1 && symbol == 2)
        } else {
            subframe_index.is_multiple_of(5) && slot == 0 && l + 2 >= symbols_per_slot
        };
        let pbch_symbol = subframe_index == 0 && slot == 1 && l < 4;
        for tone in 0..tone_count {
            if !slot_prbs[slot][tone / 12] {
                continue;
            }
            let pilot = if antenna_ports == 1 {
                tone % 6 == (shift + if l == 0 { 0 } else { 3 }) % 6
            } else {
                tone % 3 == shift % 3
            };
            if (long_crs || four_port_crs) && pilot {
                continue;
            }
            // The five guards on either side of the 62 synchronization tones
            // are also unavailable to PDSCH. Both sync and PBCH reserve 72.
            if (sync_symbol || pbch_symbol)
                && (tone_count / 2 - 36..tone_count / 2 + 36).contains(&tone)
            {
                continue;
            }
            resources.push(Resource {
                received: grid.symbols[symbol][tone],
                channel: std::array::from_fn(|port| grid.channels[symbol][port][tone]),
            });
        }
    }
    let mut llrs = symbols_to_llrs(&equalize(&resources, antenna_ports));
    let seed = u32::from(rnti) * 16_384 + (subframe_index as u32) * 512 + u32::from(pci);
    for (llr, bit) in llrs.iter_mut().zip(gold(seed)) {
        if bit == 1 {
            *llr = -*llr;
        }
    }
    llrs
}

const TURBO_COLUMN_PATTERN: [usize; 32] = [
    0, 16, 8, 24, 4, 20, 12, 28, 2, 18, 10, 26, 6, 22, 14, 30, 1, 17, 9, 25, 5, 21, 13, 29, 3, 19,
    11, 27, 7, 23, 15, 31,
];

fn subblock_output_positions(length: usize, second_parity: bool) -> Vec<Option<usize>> {
    let rows = length.div_ceil(32);
    let k_pi = rows * 32;
    let dummy = k_pi - length;
    let mut output = vec![None; k_pi];
    if second_parity {
        for (k, slot) in output.iter_mut().enumerate() {
            let pi = (TURBO_COLUMN_PATTERN[k / rows] + 32 * (k % rows) + 1) % k_pi;
            if pi >= dummy {
                *slot = Some(pi - dummy);
            }
        }
    } else {
        let mut sequence = output.iter_mut();
        for &column in &TURBO_COLUMN_PATTERN {
            for row in 0..rows {
                let padded = row * 32 + column;
                if let Some(slot) = sequence.next()
                    && padded >= dummy
                {
                    *slot = Some(padded - dummy);
                }
            }
        }
    }
    output
}

fn decode_transport_block(llrs: &[f32], transport_block_bits: usize, rv: usize) -> Option<Vec<u8>> {
    let b_bits = transport_block_bits.checked_add(24)?;
    if b_bits > 6144 {
        return None;
    }
    let k = (b_bits.div_ceil(8) * 8..=6144)
        .step_by(8)
        .find(|&candidate| turbo::interleaver_parameters(candidate).is_some())?;
    let filler = k - b_bits;
    let d = k + 4;
    let rows = d.div_ceil(32);
    let k_pi = rows * 32;
    let k_w = 3 * k_pi;
    // Circular buffer positions in transmission order.
    let streams = [
        subblock_output_positions(d, false),
        subblock_output_positions(d, false),
        subblock_output_positions(d, true),
    ];
    let mut circular: Vec<Option<(usize, usize)>> = vec![None; k_w];
    for (index, &input) in streams[0].iter().enumerate() {
        circular[index] = input.map(|bit| (0, bit));
    }
    for index in 0..k_pi {
        circular[k_pi + 2 * index] = streams[1][index].map(|bit| (1, bit));
        circular[k_pi + 2 * index + 1] = streams[2][index].map(|bit| (2, bit));
    }
    // Filler bits in systematic/first-parity streams are <NULL> on air.
    for position in circular.iter_mut().filter_map(|slot| slot.as_mut()) {
        if position.0 < 2 && position.1 < filler {
            // Mark as untransmitted by clearing the slot below.
            position.1 = usize::MAX;
        }
    }
    let n_cb = k_w;
    let k0 = rows * (2 * (n_cb / (8 * rows)) * rv + 2);
    let mut mother = vec![[0.0_f32; 3]; d];
    let mut selected = 0_usize;
    let mut j = 0_usize;
    while selected < llrs.len() {
        let position = circular[(k0 + j) % n_cb];
        j += 1;
        let Some((stream, bit)) = position else {
            continue;
        };
        if bit == usize::MAX {
            continue;
        }
        mother[bit][stream] += llrs[selected];
        selected += 1;
    }
    let input = turbo::CodeBlock {
        systematic: (0..k)
            .map(|bit| if bit < filler { 50.0 } else { mother[bit][0] })
            .collect(),
        parity1: (0..k).map(|bit| mother[bit][1]).collect(),
        parity2: (0..k).map(|bit| mother[bit][2]).collect(),
    };
    let decoded = turbo::decode_code_block(&input, 8)?;
    if decoded[..filler].iter().any(|&bit| bit != 0) {
        return None;
    }
    let payload = decoded.get(filler..filler + b_bits)?;
    let transport = payload.get(..transport_block_bits)?;
    let received_crc = payload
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

/// One CRC-confirmed SIB1 recovered from a subframe-5 PDSCH.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct Sib1Evidence {
    pub(crate) sib1: uper::Sib1,
    pub(crate) mcs: u8,
    pub(crate) transport_block_bits: usize,
    pub(crate) aggregation: usize,
    pub(crate) first_cce: usize,
}

/// Coverage state for one SIB1-scheduled LTE SI entry in a finite dwell.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SiCoverage {
    Decoded,
    WindowOutsideDwell,
    OutsideCaptureBand,
    NoEligibleSubframe,
    DecodeFailed,
    UnsupportedSchedule,
    AttemptLimit,
}

/// One distinct CRC- and UPER-confirmed LTE `SystemInformation` message.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct SystemInformationOccurrence {
    pub(crate) system_frame_number: u16,
    pub(crate) subframe: u8,
    pub(crate) window_offset_subframes: usize,
    pub(crate) redundancy_version: usize,
    pub(crate) mcs: u8,
    pub(crate) transport_block_bits: usize,
    pub(crate) aggregation: usize,
    pub(crate) first_cce: usize,
    pub(crate) system_information: si::SystemInformation,
}

/// Evidence for one entry in the SIB1 `schedulingInfoList` order.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct SystemInformationEvidence {
    /// One-based position `n` used by the TS 36.331 SI-window formula.
    pub(crate) scheduling_entry_number: usize,
    pub(crate) expected_sib_types: Vec<String>,
    pub(crate) coverage: SiCoverage,
    /// Whether SIB1 carried an undecoded non-critical-extension chain that
    /// could contain additional scheduling entries or type mappings.
    pub(crate) schedule_extension_not_decoded: bool,
    pub(crate) decode_attempts: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) occurrences: Vec<SystemInformationOccurrence>,
}

/// MIB and synchronization parameters shared by control- and data-channel searches.
pub(super) struct Downlink {
    pub(super) pci: u16,
    pub(super) antenna_ports: u8,
    pub(super) phich_group_count: usize,
    pub(super) phich_extended_duration: bool,
    pub(super) extended_cp: bool,
    pub(super) duplex_tdd: bool,
    pub(super) resource_blocks: usize,
}

/// One CRC-validated DL-SCH payload and its scheduling evidence.
pub(super) struct Transport {
    pub(super) dci: Dci1c,
    pub(super) bytes: Vec<u8>,
    pub(super) rnti: u16,
    redundancy_version: usize,
}

impl Downlink {
    pub(super) fn grid(
        &self,
        samples: &[Complex32],
        sample_rate_hz: f32,
        first_tone_hz: f64,
        subframe_useful_start: f64,
        subframe: usize,
    ) -> Option<Grid> {
        subframe_grid(
            samples,
            sample_rate_hz,
            first_tone_hz,
            subframe_useful_start,
            self.pci,
            subframe,
            self.extended_cp,
            self.resource_blocks,
        )
    }

    /// Search all format-1C common-space candidates once. An empty result
    /// distinguishes a checked subframe from a missing grid or control region.
    pub(super) fn transports(
        &self,
        grid: &Grid,
        subframe: usize,
        rntis: &[u16],
        redundancy_versions: &[usize],
    ) -> Option<Vec<Transport>> {
        let (control_symbols, grants) = decode_pdcch(
            grid,
            self.pci,
            self.antenna_ports,
            subframe,
            self.extended_cp,
            self.phich_group_count,
            self.phich_extended_duration,
            self.resource_blocks,
            rntis,
        )?;
        let mut blocks = Vec::new();
        for (dci, rnti) in grants {
            let llrs = pdsch_llrs(
                grid,
                self.pci,
                self.antenna_ports,
                subframe,
                self.duplex_tdd,
                control_symbols,
                &dci,
                self.resource_blocks,
                rnti,
            );
            if let Some((bytes, rv)) = redundancy_versions
                .iter()
                .copied()
                .filter(|&rv| rv <= 3)
                .find_map(|rv| {
                    decode_transport_block(&llrs, dci.transport_block_bits, rv)
                        .map(|bytes| (bytes, rv))
                })
            {
                blocks.push(Transport {
                    dci,
                    bytes,
                    rnti,
                    redundancy_version: rv,
                });
            }
        }
        Some(blocks)
    }
}

/// Search one SIB1 subframe (subframe 5) on an arbitrary-bandwidth grid.
#[allow(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
pub(crate) fn decode_subframe(
    samples: &[Complex32],
    sample_rate_hz: f32,
    first_tone_hz: f64,
    subframe_useful_start: f64,
    pci: u16,
    antenna_ports: u8,
    phich_group_count: usize,
    phich_extended_duration: bool,
    system_frame_number: usize,
    extended_cp: bool,
    duplex_tdd: bool,
    resource_blocks: usize,
) -> Option<Sib1Evidence> {
    let k = (system_frame_number / 2) % 4;
    let rv = [0, 2, 3, 1][k];
    let downlink = Downlink {
        pci,
        antenna_ports,
        phich_group_count,
        phich_extended_duration,
        extended_cp,
        duplex_tdd,
        resource_blocks,
    };
    let grid = downlink.grid(
        samples,
        sample_rate_hz,
        first_tone_hz,
        subframe_useful_start,
        5,
    )?;
    let Transport { dci, bytes, .. } = downlink
        .transports(&grid, 5, &[0xffff], &[rv])?
        .into_iter()
        .next()?;
    let sib1 = uper::parse(&bytes)?;
    Some(Sib1Evidence {
        sib1,
        mcs: dci.mcs,
        transport_block_bits: dci.transport_block_bits,
        aggregation: dci.aggregation,
        first_cce: dci.first_cce,
    })
}

/// Search SIB1 directly on original-rate samples for wider carriers.
/// `carrier_offset_hz` is the LTE carrier center (including measured CFO)
/// relative to the capture center; `pss_start_samples` is the useful-sample
/// start of the PSS in subframe 0 (FDD) or subframe 1/6 DwPTS (TDD) of the
/// frame numbered `system_frame_number`.
#[allow(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
pub(super) fn search_raw(
    samples: &[Complex32],
    sample_rate_hz: f32,
    carrier_offset_hz: f64,
    pci: u16,
    antenna_ports: u8,
    phich_resource: u8,
    phich_extended_duration: bool,
    pss_start_samples: f64,
    system_frame_number: u16,
    duplex_tdd: bool,
    extended_cp: bool,
    resource_blocks: usize,
) -> Option<Sib1Evidence> {
    let ts_samples = f64::from(sample_rate_hz) / TS_PER_SECOND;
    let offsets = symbol_useful_offsets_ts(extended_cp);
    let pss_symbol = if extended_cp { 5 } else { 6 };
    let mut frame_start = if duplex_tdd {
        pss_start_samples - (30_720 + offsets[2]) as f64 * ts_samples
    } else {
        pss_start_samples - offsets[pss_symbol] as f64 * ts_samples
    };
    let frame_samples = 307_200.0 * ts_samples;
    let mut sfn = i64::from(system_frame_number);
    while frame_start >= frame_samples {
        frame_start -= frame_samples;
        sfn = (sfn + 1023) % 1024;
    }
    while frame_start < 0.0 {
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    let tone_count = resource_blocks * 12;
    let first_tone_hz = carrier_offset_hz - (tone_count / 2) as f64 * 15_000.0;
    let base_groups = phich_groups(resource_blocks, phich_resource, extended_cp);
    let group_candidates: Vec<usize> = if duplex_tdd {
        let mut values = vec![0, base_groups, 2 * base_groups];
        values.sort_unstable();
        values.dedup();
        values
    } else {
        vec![base_groups]
    };
    while frame_start < samples.len() as f64 {
        if sfn % 2 == 0 {
            let subframe_start = frame_start + 5.0 * 30_720.0 * ts_samples;
            for &groups in &group_candidates {
                if let Some(evidence) = decode_subframe(
                    samples,
                    sample_rate_hz,
                    first_tone_hz,
                    subframe_start,
                    pci,
                    antenna_ports,
                    groups,
                    phich_extended_duration,
                    sfn as usize,
                    extended_cp,
                    duplex_tdd,
                    resource_blocks,
                ) {
                    return Some(evidence);
                }
            }
        }
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    None
}

const MAX_SI_DECODE_ATTEMPTS: usize = 1024;

pub(super) fn tdd_is_downlink_subframe(assignment: usize, subframe: usize) -> bool {
    const DOWNLINK: [[bool; 10]; 7] = [
        [
            true, false, false, false, false, true, false, false, false, false,
        ],
        [
            true, false, false, false, true, true, false, false, false, true,
        ],
        [
            true, false, false, true, true, true, false, false, true, true,
        ],
        [
            true, false, false, false, false, true, true, true, true, true,
        ],
        [
            true, false, false, false, true, true, true, true, true, true,
        ],
        [true, false, false, true, true, true, true, true, true, true],
        [
            true, false, false, false, false, true, false, false, false, true,
        ],
    ];
    DOWNLINK
        .get(assignment)
        .and_then(|config| config.get(subframe))
        .copied()
        .unwrap_or(false)
}

fn si_window_offset(
    entry_zero_based: usize,
    window_subframes: usize,
    period_frames: usize,
    sfn: usize,
    subframe: usize,
) -> Option<usize> {
    if window_subframes == 0 || period_frames == 0 {
        return None;
    }
    let start = entry_zero_based.checked_mul(window_subframes)?;
    if start / 10 >= period_frames {
        return None;
    }
    let period_subframes = period_frames * 10;
    let cycle_position = (sfn % period_frames) * 10 + subframe;
    let offset = (cycle_position + period_subframes - start) % period_subframes;
    (offset < window_subframes).then_some(offset)
}

/// Search SIB1-scheduled later SI windows on a sample grid whose frame clock
/// is anchored by `first_frame_start`/`first_sfn`.
///
/// Windows follow TS 36.331 §5.2.3 using entries in decoded root
/// `schedulingInfoList` order. TDD search is restricted to full downlink
/// subframes. Each candidate is decoded once at PDCCH for each PHICH group
/// trial, then all four redundancy versions are tried on cached PDSCH LLRs,
/// beginning with the normative window-offset sequence.
#[allow(
    clippy::too_many_arguments,
    reason = "physical-layer inputs are distinct quantities"
)]
pub(crate) fn search_system_information_on_grid(
    samples: &[Complex32],
    sample_rate_hz: f32,
    first_tone_hz: f64,
    pci: u16,
    antenna_ports: u8,
    phich_group_candidates: &[usize],
    phich_extended_duration: bool,
    first_frame_start: f64,
    first_sfn: i64,
    duplex_tdd: bool,
    extended_cp: bool,
    resource_blocks: usize,
    sib1: &uper::Sib1,
    stop: &AtomicBool,
) -> Vec<SystemInformationEvidence> {
    let window_subframes = usize::from(sib1.si_window_length_ms);
    let mut evidence: Vec<SystemInformationEvidence> = sib1
        .scheduling
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mut expected = Vec::new();
            if index == 0 {
                expected.push("sibType2".to_owned());
            }
            expected.extend(entry.sib_types.iter().cloned());
            SystemInformationEvidence {
                scheduling_entry_number: index + 1,
                expected_sib_types: expected,
                coverage: SiCoverage::UnsupportedSchedule,
                schedule_extension_not_decoded: sib1.has_non_critical_extension,
                decode_attempts: 0,
                occurrences: Vec::new(),
            }
        })
        .collect();
    if evidence.is_empty() {
        return evidence;
    }

    let last_tone_hz = first_tone_hz + (resource_blocks * 12) as f64 * 15_000.0;
    let half_rate_hz = f64::from(sample_rate_hz) / 2.0;
    if resource_blocks == 0
        || !first_tone_hz.is_finite()
        || first_tone_hz < -half_rate_hz
        || last_tone_hz >= half_rate_hz
    {
        for entry in &mut evidence {
            entry.coverage = SiCoverage::OutsideCaptureBand;
        }
        return evidence;
    }
    if phich_group_candidates.is_empty() {
        return evidence;
    }

    let valid_schedule: Vec<bool> = sib1
        .scheduling
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            window_subframes > 0
                && entry.periodicity_frames > 0
                && index * window_subframes / 10 < usize::from(entry.periodicity_frames)
        })
        .collect();
    let mut window_seen = vec![false; evidence.len()];
    let mut eligible_seen = vec![false; evidence.len()];
    let mut seen_bytes: Vec<BTreeSet<Vec<u8>>> = vec![BTreeSet::new(); evidence.len()];
    let frame_samples = f64::from(sample_rate_hz) / 100.0;
    let subframe_samples = f64::from(sample_rate_hz) / 1000.0;
    let mut frame_start = first_frame_start;
    let mut sfn = first_sfn;
    while frame_start >= frame_samples {
        frame_start -= frame_samples;
        sfn = (sfn + 1023) % 1024;
    }
    while frame_start < 0.0 {
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }
    let mut total_attempts = 0_usize;
    let mut scan_incomplete = false;

    'frames: while frame_start < samples.len() as f64 {
        for subframe in 0..10_usize {
            if stop.load(Ordering::Relaxed) {
                scan_incomplete = true;
                break 'frames;
            }
            let subframe_start = frame_start + subframe as f64 * subframe_samples;
            if subframe_start >= samples.len() as f64 {
                continue;
            }
            let grid = std::cell::OnceCell::new();
            for index in 0..evidence.len() {
                if !valid_schedule[index] {
                    continue;
                }
                let Some(window_offset) = si_window_offset(
                    index,
                    window_subframes,
                    usize::from(sib1.scheduling[index].periodicity_frames),
                    sfn as usize,
                    subframe,
                ) else {
                    continue;
                };
                window_seen[index] = true;
                if subframe_start + subframe_samples > samples.len() as f64
                    || (subframe == 5 && sfn % 2 == 0)
                    || (duplex_tdd
                        && !sib1.tdd_subframe_assignment.is_some_and(|assignment| {
                            tdd_is_downlink_subframe(usize::from(assignment), subframe)
                        }))
                {
                    continue;
                }
                eligible_seen[index] = true;
                let sequence = [0_usize, 2, 3, 1];
                let normative = sequence[window_offset % sequence.len()];
                let mut redundancy_versions = vec![normative];
                redundancy_versions.extend(sequence.into_iter().filter(|rv| *rv != normative));
                'groups: for &groups in phich_group_candidates {
                    if stop.load(Ordering::Relaxed) {
                        scan_incomplete = true;
                        break 'frames;
                    }
                    if total_attempts >= MAX_SI_DECODE_ATTEMPTS {
                        scan_incomplete = true;
                        break 'frames;
                    }
                    total_attempts += 1;
                    evidence[index].decode_attempts += 1;
                    let downlink = Downlink {
                        pci,
                        antenna_ports,
                        phich_group_count: groups,
                        phich_extended_duration,
                        extended_cp,
                        duplex_tdd,
                        resource_blocks,
                    };
                    let grid = grid.get_or_init(|| {
                        downlink.grid(
                            samples,
                            sample_rate_hz,
                            first_tone_hz,
                            subframe_start,
                            subframe,
                        )
                    });
                    let Some(Transport {
                        dci,
                        bytes,
                        redundancy_version,
                        ..
                    }) = grid
                        .as_ref()
                        .and_then(|grid| {
                            downlink.transports(grid, subframe, &[0xffff], &redundancy_versions)
                        })
                        .and_then(|blocks| blocks.into_iter().next())
                    else {
                        continue 'groups;
                    };
                    if !seen_bytes[index].insert(bytes.clone()) {
                        break 'groups;
                    }
                    if let Some(system_information) = si::parse(&bytes) {
                        evidence[index]
                            .occurrences
                            .push(SystemInformationOccurrence {
                                system_frame_number: sfn as u16,
                                subframe: subframe as u8,
                                window_offset_subframes: window_offset,
                                redundancy_version,
                                mcs: dci.mcs,
                                transport_block_bits: dci.transport_block_bits,
                                aggregation: dci.aggregation,
                                first_cce: dci.first_cce,
                                system_information,
                            });
                    }
                    break 'groups;
                }
            }
        }
        frame_start += frame_samples;
        sfn = (sfn + 1) % 1024;
    }

    for (index, entry) in evidence.iter_mut().enumerate() {
        entry.coverage = if !valid_schedule[index] {
            SiCoverage::UnsupportedSchedule
        } else if !entry.occurrences.is_empty() {
            SiCoverage::Decoded
        } else if scan_incomplete {
            SiCoverage::AttemptLimit
        } else if !window_seen[index] {
            SiCoverage::WindowOutsideDwell
        } else if !eligible_seen[index] {
            SiCoverage::NoEligibleSubframe
        } else {
            SiCoverage::DecodeFailed
        };
    }
    evidence
}

fn parse_dci1c(
    bits: &[u8],
    resource_blocks: usize,
    aggregation: usize,
    first_cce: usize,
) -> Option<Dci1c> {
    let step = if resource_blocks < 50 { 2 } else { 4 };
    let length = dci1c_payload_bits(resource_blocks);
    if bits.len() != length {
        return None;
    }
    let gap_bit = usize::from(resource_blocks >= 50);
    let second_gap = gap_bit != 0 && bits[0] == 1;
    let units = virtual_blocks(resource_blocks, second_gap) / step;
    let mut position = gap_bit;
    let assignment_bits = length - gap_bit - 5;
    let riv = bits[position..position + assignment_bits]
        .iter()
        .fold(0_usize, |value, &bit| (value << 1) | usize::from(bit));
    position += assignment_bits;
    let (start_unit, length_units) = decode_riv(riv, units)?;
    let mcs = bits[position..position + 5]
        .iter()
        .fold(0_u8, |value, &bit| (value << 1) | bit);
    Some(Dci1c {
        resource_block_start: start_unit * step,
        resource_block_length: length_units * step,
        second_gap,
        mcs,
        transport_block_bits: *FORMAT_1C_TBS.get(usize::from(mcs))?,
        aggregation,
        first_cce,
    })
}

#[cfg(test)]
mod tests;
