//! Recover MIB-NB from one self-decodable NPBCH sub-block.
//!
//! TS 36.212 §6.4.1 reuses the LTE BCH processing in §5.3.1 with a 34-bit
//! transport block and 1600 rate-matched bits. TS 36.211 §10.2.4 defines the
//! 200-bit sub-blocks, second scrambling, and resource-element mapping.
//! TS 36.331 defines the `MasterInformationBlock-NB` bit layout.

use rustfft::num_complex::Complex32;
use serde::Serialize;

use super::{NsssMatcher, SYMBOLS_PER_BLOCK, symbol_useful_offsets};
use crate::dsp::gold;

pub(super) const MIB_BITS: usize = 34;
const CRC_BITS: usize = 16;
const CODE_INPUT_BITS: usize = MIB_BITS + CRC_BITS;
pub(super) const SUBBLOCK_BITS: usize = 200;
const SUBBLOCKS: usize = 8;
const STATE_COUNT: usize = 64;
const CRC16_POLYNOMIAL: u16 = 0x1021;
const GENERATORS: [usize; 3] = [0x6d, 0x4f, 0x57];
const PERMUTED_COLUMNS: [usize; 32] = [
    1, 17, 9, 25, 5, 21, 13, 29, 3, 19, 11, 27, 7, 23, 15, 31, 0, 16, 8, 24, 4, 20, 12, 28, 2, 18,
    10, 26, 6, 22, 14, 30,
];

/// Raster offset encoded by `ChannelRasterOffset-NB-r13`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RasterOffset {
    KhzMinus7Dot5,
    KhzMinus2Dot5,
    Khz2Dot5,
    Khz7Dot5,
}

impl RasterOffset {
    fn from_bits(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::KhzMinus7Dot5,
            1 => Self::KhzMinus2Dot5,
            2 => Self::Khz2Dot5,
            3 => Self::Khz7Dot5,
            _ => return None,
        })
    }
}

/// Operation-mode details from `operationModeInfo-r13`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub(crate) enum OperationMode {
    InbandSamePci {
        eutra_crs_sequence_info: u8,
    },
    InbandDifferentPci {
        eutra_num_crs_ports_same_as_nrs: bool,
        raster_offset: RasterOffset,
    },
    Guardband {
        raster_offset: RasterOffset,
    },
    Standalone,
}

/// Decoded Release-13 MIB-NB fields. Later-release assignments in the spare
/// field are preserved numerically rather than interpreted here.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct MibNb {
    pub(super) system_frame_number_msb: u8,
    pub(super) hyper_sfn_lsb: u8,
    pub(super) scheduling_info_sib1: u8,
    pub(super) system_info_value_tag: u8,
    pub(super) ab_enabled: bool,
    pub(super) operation_mode: OperationMode,
    pub(super) additional_transmission_sib1: bool,
    pub(super) spare_bits: u16,
}

/// One CRC-valid MIB-NB recovered from a complete sub-block.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Broadcast {
    pub(crate) antenna_ports: u8,
    pub(crate) subblock_index: usize,
    pub(crate) system_frame_number_at_subblock: u16,
    pub(crate) mib: MibNb,
    /// Channelized sample index of the CP start of the frame carrying
    /// `system_frame_number_at_subblock`, filled by the frame search.
    #[serde(skip)]
    pub(crate) aligned_frame_start_channel_sample: usize,
}

fn read_bits(bits: &[u8]) -> u32 {
    bits.iter()
        .fold(0, |value, &bit| (value << 1) | u32::from(bit))
}

/// Parse the 34 transmitted MIB-NB bits after CRC validation.
pub(super) fn parse_mib(bits: &[u8; MIB_BITS]) -> Option<MibNb> {
    if bits.iter().any(|&bit| bit > 1) {
        return None;
    }
    let operation_mode = match read_bits(&bits[16..18]) {
        0 => OperationMode::InbandSamePci {
            eutra_crs_sequence_info: read_bits(&bits[18..23]) as u8,
        },
        1 => OperationMode::InbandDifferentPci {
            eutra_num_crs_ports_same_as_nrs: bits[18] == 0,
            raster_offset: RasterOffset::from_bits(read_bits(&bits[19..21]) as u8)?,
        },
        2 => OperationMode::Guardband {
            raster_offset: RasterOffset::from_bits(read_bits(&bits[18..20]) as u8)?,
        },
        3 => OperationMode::Standalone,
        _ => return None,
    };
    Some(MibNb {
        system_frame_number_msb: read_bits(&bits[0..4]) as u8,
        hyper_sfn_lsb: read_bits(&bits[4..6]) as u8,
        scheduling_info_sib1: read_bits(&bits[6..10]) as u8,
        system_info_value_tag: read_bits(&bits[10..15]) as u8,
        ab_enabled: bits[15] == 1,
        operation_mode,
        additional_transmission_sib1: bits[23] == 1,
        spare_bits: read_bits(&bits[24..34]) as u16,
    })
}

fn crc16(bits: &[u8]) -> u16 {
    let mut crc = 0;
    for &bit in bits {
        let feedback = (crc >> (CRC_BITS - 1)) ^ u16::from(bit);
        crc <<= 1;
        if feedback != 0 {
            crc ^= CRC16_POLYNOMIAL;
        }
    }
    crc
}

fn stream_order() -> Vec<usize> {
    let rows = CODE_INPUT_BITS.div_ceil(PERMUTED_COLUMNS.len());
    let padding = rows * PERMUTED_COLUMNS.len() - CODE_INPUT_BITS;
    let mut order = Vec::with_capacity(CODE_INPUT_BITS);
    for column in PERMUTED_COLUMNS {
        for row in 0..rows {
            let padded = row * PERMUTED_COLUMNS.len() + column;
            if padded >= padding {
                order.push(padded - padding);
            }
        }
    }
    order
}

const PARITY_FROM_LOWER_PREDECESSOR: [usize; STATE_COUNT] = {
    let mut parities = [0; STATE_COUNT];
    let mut state = 0;
    while state < STATE_COUNT {
        let mut stream = 0;
        while stream < GENERATORS.len() {
            let parity = (state & GENERATORS[stream]).count_ones() as usize & 1;
            parities[state] |= parity << stream;
            stream += 1;
        }
        state += 1;
    }
    parities
};

#[derive(Clone, Copy)]
struct Path {
    metric: f64,
    bits: u64,
}

impl Path {
    const UNREACHABLE: Self = Self {
        metric: f64::NEG_INFINITY,
        bits: 0,
    };
}

fn advance_from(mother: &[[f64; GENERATORS.len()]; CODE_INPUT_BITS], initial_state: usize) -> Path {
    let mut paths = [Path::UNREACHABLE; STATE_COUNT];
    paths[initial_state] = Path {
        metric: 0.0,
        bits: initial_state as u64,
    };
    for row in mother {
        paths = std::array::from_fn(|state| {
            let lower = paths[state / 2];
            let upper = paths[state / 2 + STATE_COUNT / 2];
            let parities = PARITY_FROM_LOWER_PREDECESSOR[state];
            let branch: f64 = row
                .iter()
                .enumerate()
                .map(|(stream, &llr)| {
                    if parities & (1 << stream) == 0 {
                        llr
                    } else {
                        -llr
                    }
                })
                .sum();
            let lower_metric = lower.metric + branch;
            let upper_metric = upper.metric - branch;
            let (metric, bits) = if lower_metric >= upper_metric {
                (lower_metric, lower.bits)
            } else {
                (upper_metric, upper.bits)
            };
            Path {
                metric,
                bits: (bits << 1) | (state as u64 & 1),
            }
        });
    }
    paths[initial_state]
}

fn decode_tail_biting(mother: &[[f64; GENERATORS.len()]; CODE_INPUT_BITS]) -> u64 {
    (0..STATE_COUNT)
        .map(|state| advance_from(mother, state))
        .max_by(|a, b| a.metric.total_cmp(&b.metric))
        .map_or(0, |path| path.bits)
}

/// Decode one 200-bit sub-block after its repetitions have been summed and
/// the second-stage rotation has been removed. Positive LLRs favor zero.
pub(super) fn decode_subblock(
    llrs: &[f32; SUBBLOCK_BITS],
    cell_id: u16,
    subblock_index: usize,
    antenna_ports: u8,
) -> Option<Broadcast> {
    if cell_id > 503 || subblock_index >= SUBBLOCKS || !matches!(antenna_ports, 1 | 2) {
        return None;
    }
    if llrs.iter().any(|llr| !llr.is_finite()) || llrs.iter().all(|&llr| llr == 0.0) {
        return None;
    }
    let order = stream_order();
    let offset = subblock_index * SUBBLOCK_BITS;
    let signs = gold(u32::from(cell_id)).skip(offset);
    let mut mother = [[0.0; GENERATORS.len()]; CODE_INPUT_BITS];
    for (index, (&llr, sign)) in llrs.iter().zip(signs).enumerate() {
        let circular = (offset + index) % (CODE_INPUT_BITS * GENERATORS.len());
        let stream = circular / CODE_INPUT_BITS;
        let bit_index = order[circular % CODE_INPUT_BITS];
        let llr = f64::from(llr);
        mother[bit_index][stream] += if sign == 0 { llr } else { -llr };
    }
    if mother.iter().flatten().all(|&llr| llr == 0.0) {
        return None;
    }
    let path = decode_tail_biting(&mother);
    let coded: [u8; CODE_INPUT_BITS] =
        std::array::from_fn(|index| ((path >> (CODE_INPUT_BITS - 1 - index)) & 1) as u8);
    let (mib_bits, received_crc) = coded.split_at(MIB_BITS);
    let mask = if antenna_ports == 1 { 0 } else { u16::MAX };
    let received_crc = read_bits(received_crc) as u16;
    if received_crc ^ mask != crc16(mib_bits) {
        return None;
    }
    let mib_bits: [u8; MIB_BITS] = mib_bits.try_into().ok()?;
    let mib = parse_mib(&mib_bits)?;
    let system_frame_number_at_subblock =
        ((u16::from(mib.system_frame_number_msb) << 6) + (subblock_index as u16) * 8) % 1024;
    Some(Broadcast {
        antenna_ports,
        subblock_index,
        system_frame_number_at_subblock,
        mib,
        aligned_frame_start_channel_sample: 0,
    })
}

pub(super) fn reference_symbols(cell_id: u16, slot: usize, symbol: usize) -> [Complex32; 2] {
    let cell = u32::from(cell_id);
    let seed = 1024 * (7 * (slot + 1) + symbol + 1) as u32 * (2 * cell + 1) + 2 * cell + 1;
    let mut sequence = gold(seed).skip(2 * 109);
    std::array::from_fn(|_| {
        let re = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
        let im = 1.0 - 2.0 * f32::from(sequence.next().unwrap_or(0));
        Complex32::new(re, im) * std::f32::consts::FRAC_1_SQRT_2
    })
}

fn interpolate_many(positions: &[usize], samples: &[Complex32]) -> [Complex32; 12] {
    debug_assert!(positions.len() >= 2 && positions.len() == samples.len());
    let phase_step = |left: usize, right: usize| {
        (samples[left].conj() * samples[right]).arg() / (positions[right] - positions[left]) as f32
    };
    std::array::from_fn(|tone| {
        if tone <= positions[0] {
            samples[0]
                * Complex32::from_polar(1.0, phase_step(0, 1) * (tone as f32 - positions[0] as f32))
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
}

pub(super) fn channel_estimates(
    matcher: &mut NsssMatcher,
    input: &[Complex32],
    block_useful_start: usize,
    cell_id: u16,
    subframe: usize,
) -> Option<[[[Complex32; 12]; SYMBOLS_PER_BLOCK]; 2]> {
    let offsets = symbol_useful_offsets();
    let shift = usize::from(cell_id % 6);
    // Block symbol, slot, symbol within slot.
    let pilot_symbols = [(2, 0, 5), (3, 0, 6), (9, 1, 5), (10, 1, 6)];
    let mut pilot_tones = [[Complex32::default(); 12]; 4];
    for (tones, &(block_symbol, _, _)) in pilot_tones.iter_mut().zip(&pilot_symbols) {
        *tones = matcher.tones(input, block_useful_start + offsets[block_symbol])?;
    }
    let mut pilots = [[[Complex32::default(); 12]; 4]; 2];
    for (pilot_index, &(_, slot, _)) in pilot_symbols.iter().enumerate() {
        // The paired NRS symbols in one slot use complementary tone offsets.
        // Combining them gives four pilot tones for this channel estimate.
        let paired_index = pilot_index ^ 1;
        for (port, port_pilots) in pilots.iter_mut().enumerate() {
            let mut measured: Vec<(usize, Complex32)> = Vec::with_capacity(4);
            for measured_index in [pilot_index, paired_index] {
                let (_, measured_slot, measured_symbol) = pilot_symbols[measured_index];
                debug_assert_eq!(measured_slot, slot);
                let references =
                    reference_symbols(cell_id, 2 * subframe + measured_slot, measured_symbol);
                let v = match (port, measured_symbol) {
                    (0, 5) | (1, 6) => 0,
                    _ => 3,
                };
                let positions = [(v + shift) % 6, (v + shift) % 6 + 6];
                for (reference_index, position) in positions.into_iter().enumerate() {
                    measured.push((
                        position,
                        pilot_tones[measured_index][position] * references[reference_index].conj(),
                    ));
                }
            }
            measured.sort_unstable_by_key(|(position, _)| *position);
            let positions: Vec<_> = measured.iter().map(|(position, _)| *position).collect();
            let samples: Vec<_> = measured.iter().map(|(_, sample)| *sample).collect();
            port_pilots[pilot_index] = interpolate_many(&positions, &samples);
        }
    }
    let pilot_block_symbols = [2, 3, 9, 10];
    Some(std::array::from_fn(|port| {
        std::array::from_fn(|symbol| {
            if symbol <= pilot_block_symbols[0] {
                pilots[port][0]
            } else if symbol >= pilot_block_symbols[3] {
                pilots[port][3]
            } else {
                let upper = pilot_block_symbols
                    .iter()
                    .position(|&pilot| symbol <= pilot)
                    .unwrap_or(3);
                let lower = upper - 1;
                let weight = (symbol - pilot_block_symbols[lower]) as f32
                    / (pilot_block_symbols[upper] - pilot_block_symbols[lower]) as f32;
                std::array::from_fn(|tone| {
                    pilots[port][lower][tone] * (1.0 - weight) + pilots[port][upper][tone] * weight
                })
            }
        })
    }))
}

fn reserved(subframe_symbol: usize, tone: usize, shift: usize) -> bool {
    let nrs = matches!(subframe_symbol, 5 | 6 | 12 | 13)
        && [shift, shift + 6, (shift + 3) % 6, (shift + 3) % 6 + 6].contains(&tone);
    let crs = matches!(subframe_symbol, 4 | 7 | 8 | 11) && tone % 3 == shift % 3;
    nrs || crs
}

fn theta(cell_id: u16, repetition: usize, symbols: usize) -> Vec<Complex32> {
    let cell = u32::from(cell_id);
    let seed = (cell + 1) * ((repetition as u32 + 1).pow(3)) * 512 + cell;
    let mut sequence = gold(seed);
    (0..symbols)
        .map(|_| {
            let first = sequence.next().unwrap_or(0);
            let second = sequence.next().unwrap_or(0);
            match (first, second) {
                (0, 0) => Complex32::new(1.0, 0.0),
                (0, 1) => Complex32::new(-1.0, 0.0),
                (1, 0) => Complex32::new(0.0, 1.0),
                _ => Complex32::new(0.0, -1.0),
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct Resource {
    pub(super) received: Complex32,
    pub(super) channel: [Complex32; 2],
}

pub(super) fn diversity_pair(first: Resource, second: Resource) -> [Complex32; 2] {
    let a0 = first.channel[0];
    let b0 = first.channel[1];
    let a1 = second.channel[0].conj();
    let b1 = second.channel[1].conj();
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

fn demod_frame(
    matcher: &mut NsssMatcher,
    input: &[Complex32],
    block_useful_start: usize,
    cell_id: u16,
    repetition: usize,
) -> Option<[[f32; SUBBLOCK_BITS]; 2]> {
    let channels = channel_estimates(matcher, input, block_useful_start, cell_id, 0)?;
    let offsets = symbol_useful_offsets();
    let rotations = theta(cell_id, repetition, SUBBLOCK_BITS / 2);
    let shift = usize::from(cell_id % 6);
    let mut resources = Vec::with_capacity(SUBBLOCK_BITS / 2);
    for (block_symbol, &offset) in offsets.iter().enumerate() {
        let tones = matcher.tones(input, block_useful_start + offset)?;
        for (tone, &received) in tones.iter().enumerate() {
            if reserved(block_symbol + 3, tone, shift) {
                continue;
            }
            resources.push(Resource {
                received,
                channel: [
                    channels[0][block_symbol][tone],
                    channels[1][block_symbol][tone],
                ],
            });
        }
    }
    if resources.len() != SUBBLOCK_BITS / 2 {
        return None;
    }
    for (resource, rotation) in resources.iter_mut().zip(&rotations) {
        resource.received *= rotation.conj();
    }
    let mut output = [[0.0; SUBBLOCK_BITS]; 2];
    for (index, pair) in resources.as_chunks::<2>().0.iter().enumerate() {
        let derotated = *pair;
        let one = derotated.map(|resource| resource.received * resource.channel[0].conj());
        let two = diversity_pair(derotated[0], derotated[1]);
        for (hypothesis, symbols) in [one, two].into_iter().enumerate() {
            for (symbol_index, value) in symbols.into_iter().enumerate() {
                let bit = (index * 2 + symbol_index) * 2;
                output[hypothesis][bit] = value.re;
                output[hypothesis][bit + 1] = value.im;
            }
        }
    }
    Some(output)
}

/// Decode MIB-NB from eight consecutive repetitions of one aligned sub-block.
pub(super) fn decode_frames(
    input: &[Complex32],
    cell_id: u16,
    block_useful_starts: &[usize],
) -> Option<Broadcast> {
    if block_useful_starts.len() != SUBBLOCKS {
        return None;
    }
    let mut matcher = NsssMatcher::new();
    let mut frames = Vec::with_capacity(SUBBLOCKS);
    for (repetition, &start) in block_useful_starts.iter().enumerate() {
        frames.push(demod_frame(
            &mut matcher,
            input,
            start,
            cell_id,
            repetition,
        )?);
    }
    for subblock_index in 0..SUBBLOCKS {
        for antenna_ports in [1_u8, 2] {
            let hypothesis = usize::from(antenna_ports - 1);
            let mut aggregate = [0.0; SUBBLOCK_BITS];
            for frame in &frames {
                for (output, &llr) in aggregate.iter_mut().zip(&frame[hypothesis]) {
                    *output += llr;
                }
            }
            if let Some(broadcast) =
                decode_subblock(&aggregate, cell_id, subblock_index, antenna_ports)
            {
                return Some(broadcast);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_bits(bits: &mut Vec<u8>, value: u32, count: usize) {
        for shift in (0..count).rev() {
            bits.push(((value >> shift) & 1) as u8);
        }
    }

    fn mib_bits(mode: u32, mode_content: u32) -> [u8; MIB_BITS] {
        let mut bits = Vec::new();
        push_bits(&mut bits, 0b1010, 4);
        push_bits(&mut bits, 0b10, 2);
        push_bits(&mut bits, 9, 4);
        push_bits(&mut bits, 17, 5);
        push_bits(&mut bits, 1, 1);
        push_bits(&mut bits, mode, 2);
        push_bits(&mut bits, mode_content, 5);
        push_bits(&mut bits, 0x2a5, 11);
        bits.try_into().unwrap()
    }

    fn encode_subblock(
        mib: &[u8; MIB_BITS],
        cell_id: u16,
        subblock_index: usize,
        antenna_ports: u8,
    ) -> [f32; SUBBLOCK_BITS] {
        let mask = if antenna_ports == 1 { 0 } else { u16::MAX };
        let crc = crc16(mib) ^ mask;
        let mut coded = Vec::from(*mib);
        for shift in (0..CRC_BITS).rev() {
            coded.push(((crc >> shift) & 1) as u8);
        }
        let mut state = 0_usize;
        for &bit in &coded[CODE_INPUT_BITS - 6..] {
            state = ((state & 0x1f) << 1) | usize::from(bit);
        }
        let mut streams = [[0_u8; GENERATORS.len()]; CODE_INPUT_BITS];
        for (index, &bit) in coded.iter().enumerate() {
            let oldest = (state >> 5) & 1;
            state = ((state & 0x1f) << 1) | usize::from(bit);
            let mut parities = PARITY_FROM_LOWER_PREDECESSOR[state];
            if oldest == 1 {
                parities ^= 0b111;
            }
            for (stream, output) in streams[index].iter_mut().enumerate() {
                *output = ((parities >> stream) & 1) as u8;
            }
        }
        let order = stream_order();
        let circular: Vec<u8> = (0..GENERATORS.len())
            .flat_map(|stream| order.iter().map(move |&bit| streams[bit][stream]))
            .collect();
        let offset = subblock_index * SUBBLOCK_BITS;
        let signs: Vec<_> = gold(u32::from(cell_id))
            .skip(offset)
            .take(SUBBLOCK_BITS)
            .collect();
        std::array::from_fn(|index| {
            let transmitted = circular[(offset + index) % circular.len()] ^ signs[index];
            if transmitted == 0 { 4.0 } else { -4.0 }
        })
    }

    fn channel(port: usize, tone: usize) -> Complex32 {
        let centers = [Complex32::new(0.52, 0.21), Complex32::new(-0.28, 0.83)];
        let bin = tone as f32 - 6.0;
        centers[port]
            + Complex32::from_polar(
                0.13,
                -std::f32::consts::TAU * bin * (port + 1) as f32 / 128.0,
            )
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

    fn waveform(
        mib: &[u8; MIB_BITS],
        cell_id: u16,
        subblock_index: usize,
        antenna_ports: u8,
    ) -> (Vec<Complex32>, Vec<usize>) {
        let llrs = encode_subblock(mib, cell_id, subblock_index, antenna_ports);
        let qpsk: Vec<_> = llrs
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                Complex32::new(
                    if pair[0] >= 0.0 { 0.5 } else { -0.5 },
                    if pair[1] >= 0.0 { 0.5 } else { -0.5 },
                ) * 2.0_f32.sqrt()
            })
            .collect();
        let first_frame = 1000;
        let mut input = vec![Complex32::default(); first_frame + 8 * 19_200];
        let mut starts = Vec::new();
        let offsets = symbol_useful_offsets();
        let shift = usize::from(cell_id % 6);
        for repetition in 0..8 {
            let frame_start = first_frame + repetition * 19_200;
            let block_useful = frame_start + 412;
            starts.push(block_useful);
            let rotations = theta(cell_id, repetition, qpsk.len());
            let mut grid = [[[Complex32::default(); 12]; SYMBOLS_PER_BLOCK]; 2];
            let mut data = qpsk
                .iter()
                .zip(&rotations)
                .map(|(symbol, rotation)| symbol * rotation);
            for (symbol, row) in grid[0].iter_mut().enumerate() {
                for (tone, output) in row.iter_mut().enumerate() {
                    if reserved(symbol + 3, tone, shift) {
                        continue;
                    }
                    let Some(value) = data.next() else { continue };
                    *output = value;
                }
            }
            if antenna_ports == 2 {
                let mut positions = Vec::new();
                for symbol in 0..SYMBOLS_PER_BLOCK {
                    for tone in 0..12 {
                        if !reserved(symbol + 3, tone, shift) {
                            positions.push((symbol, tone));
                        }
                    }
                }
                let symbols: Vec<_> = positions
                    .iter()
                    .map(|&(symbol, tone)| grid[0][symbol][tone])
                    .collect();
                for (pair, values) in symbols.as_chunks::<2>().0.iter().enumerate() {
                    let (s0, t0) = positions[pair * 2];
                    let (s1, t1) = positions[pair * 2 + 1];
                    let gain = std::f32::consts::FRAC_1_SQRT_2;
                    grid[0][s0][t0] = values[0] * gain;
                    grid[0][s1][t1] = values[1] * gain;
                    grid[1][s0][t0] = -values[1].conj() * gain;
                    grid[1][s1][t1] = values[0].conj() * gain;
                }
            }
            for (block_symbol, slot, symbol) in [(2, 0, 5), (3, 0, 6), (9, 1, 5), (10, 1, 6)] {
                let references = reference_symbols(cell_id, slot, symbol);
                for (port, port_grid) in
                    grid.iter_mut().enumerate().take(usize::from(antenna_ports))
                {
                    let v = match (port, symbol) {
                        (0, 5) | (1, 6) => 0,
                        _ => 3,
                    };
                    let positions = [(v + shift) % 6, (v + shift) % 6 + 6];
                    for (index, tone) in positions.into_iter().enumerate() {
                        port_grid[block_symbol][tone] = references[index];
                    }
                }
            }
            for symbol in 0..SYMBOLS_PER_BLOCK {
                let tones: [Complex32; 12] = std::array::from_fn(|tone| {
                    (0..usize::from(antenna_ports))
                        .map(|port| grid[port][symbol][tone] * channel(port, tone))
                        .sum()
                });
                add_symbol(
                    &mut input,
                    block_useful + offsets[symbol],
                    if symbol == 4 { 10 } else { 9 },
                    &tones,
                );
            }
        }
        (input, starts)
    }

    #[test]
    fn parses_each_operation_mode() {
        assert_eq!(
            parse_mib(&mib_bits(0, 0b10101)).unwrap().operation_mode,
            OperationMode::InbandSamePci {
                eutra_crs_sequence_info: 0b10101,
            }
        );
        assert_eq!(
            parse_mib(&mib_bits(1, 0b0_10_00)).unwrap().operation_mode,
            OperationMode::InbandDifferentPci {
                eutra_num_crs_ports_same_as_nrs: true,
                raster_offset: RasterOffset::Khz2Dot5,
            }
        );
        assert_eq!(
            parse_mib(&mib_bits(2, 0b11_000)).unwrap().operation_mode,
            OperationMode::Guardband {
                raster_offset: RasterOffset::Khz7Dot5,
            }
        );
        assert_eq!(
            parse_mib(&mib_bits(3, 0)).unwrap().operation_mode,
            OperationMode::Standalone
        );
        let mut with_additional = mib_bits(3, 0);
        with_additional[23] = 1;
        let parsed = parse_mib(&with_additional).unwrap();
        assert!(parsed.additional_transmission_sib1);
        assert_eq!(parsed.spare_bits, 0x2a5);
    }

    #[test]
    fn decodes_forward_encoded_subblocks_and_rejects_wrong_hypotheses() {
        let mib = mib_bits(3, 0);
        for (subblock_index, antenna_ports) in [(0, 1), (5, 2), (7, 1)] {
            let llrs = encode_subblock(&mib, 321, subblock_index, antenna_ports);
            let decoded = decode_subblock(&llrs, 321, subblock_index, antenna_ports).unwrap();
            assert_eq!(decoded.mib, parse_mib(&mib).unwrap());
            assert_eq!(decoded.antenna_ports, antenna_ports);
            assert_eq!(
                decoded.system_frame_number_at_subblock,
                (0b1010 << 6) + (subblock_index as u16) * 8
            );
            assert!(decode_subblock(&llrs, 322, subblock_index, antenna_ports).is_none());
            assert!(decode_subblock(&llrs, 321, subblock_index, 3 - antenna_ports).is_none());
        }
        assert!(decode_subblock(&[0.0; SUBBLOCK_BITS], 321, 0, 1).is_none());
    }

    #[test]
    fn demodulates_synthetic_waveform_for_both_port_counts() {
        let mib = mib_bits(3, 0);
        for antenna_ports in [1, 2] {
            let (input, starts) = waveform(&mib, 321, 5, antenna_ports);
            let expected = encode_subblock(&mib, 321, 5, antenna_ports);
            let mut matcher = NsssMatcher::new();
            let demodulated = demod_frame(&mut matcher, &input, starts[0], 321, 0).unwrap();
            let agreements = demodulated[usize::from(antenna_ports - 1)]
                .iter()
                .zip(&expected)
                .filter(|(actual, wanted)| actual.signum() == wanted.signum())
                .count();
            if antenna_ports == 1 {
                assert_eq!(agreements, SUBBLOCK_BITS);
            } else {
                assert!(agreements > SUBBLOCK_BITS / 2);
            }
            let decoded = decode_frames(&input, 321, &starts).unwrap();
            assert_eq!(decoded.antenna_ports, antenna_ports);
            assert_eq!(decoded.subblock_index, 5);
            assert_eq!(decoded.mib, parse_mib(&mib).unwrap());
        }
    }
}
