//! Demodulate default-table PDSCH and validate its LDPC transport block.

use super::{Dci, DownlinkSlot, dmrs_reference, extract_symbol, symbol_useful_starts};
use crate::SAMPLE_RATE;
use crate::dsp::gold;
use rustfft::num_complex::Complex32;
use std::f64::consts::TAU;

const TBS_TABLE: [usize; 93] = [
    24, 32, 40, 48, 56, 64, 72, 80, 88, 96, 104, 112, 120, 128, 136, 144, 152, 160, 168, 176, 184,
    192, 208, 224, 240, 256, 272, 288, 304, 320, 336, 352, 368, 384, 408, 432, 456, 480, 504, 528,
    552, 576, 608, 640, 672, 704, 736, 768, 808, 848, 888, 928, 984, 1032, 1064, 1128, 1160, 1192,
    1224, 1256, 1288, 1320, 1352, 1416, 1480, 1544, 1608, 1672, 1736, 1800, 1864, 1928, 2024, 2088,
    2152, 2216, 2280, 2408, 2472, 2536, 2600, 2664, 2728, 2792, 2856, 2976, 3104, 3240, 3368, 3496,
    3624, 3752, 3824,
];
const MCS_RATE_X1024_QPSK: [usize; 10] = [120, 157, 193, 251, 308, 379, 449, 526, 602, 679];

/// TS 38.211 §7.4.1.1: DCI 1_0 uses a single-symbol type-1 DM-RS,
/// with additional position pos2 for the default downlink allocation.
fn reference_symbols(dci: &Dci, type_a: u8) -> Vec<usize> {
    if matches!(dci.time_index, 5..=10 | 14 | 15) {
        let mut pilots = vec![dci.start_symbol];
        if dci.symbol_length >= 7 {
            pilots.push(dci.start_symbol + 4);
        }
        pilots
    } else {
        let mut pilots = vec![usize::from(type_a)];
        match dci.start_symbol + dci.symbol_length {
            8..=9 => pilots.push(7),
            10..=12 => pilots.extend([6, 9]),
            13.. => pilots.extend([7, 11]),
            _ => {}
        }
        pilots
    }
}

pub(super) fn transport_block_size(dci: &Dci, type_a: u8) -> Option<usize> {
    let rate = *MCS_RATE_X1024_QPSK.get(usize::from(dci.mcs))?;
    let reserved = if dci.symbol_length == 2 { 6 } else { 12 };
    let n_re_prb =
        (12 * dci.symbol_length).checked_sub(reserved * reference_symbols(dci, type_a).len())?;
    let prb_count = dci.rb_length;
    let tb_scaling = dci.tb_scaling;
    let n_re = n_re_prb.min(156) * prb_count;
    let n_info = n_re * rate * 2 / 1024 / (1_usize << tb_scaling);
    if n_info == 0 || n_info > 3824 {
        return None;
    }
    let n = (usize::BITS - n_info.leading_zeros() - 1)
        .saturating_sub(6)
        .max(3) as usize;
    let quantized = (24).max((1 << n) * (n_info / (1 << n)));
    TBS_TABLE.iter().copied().find(|&tbs| tbs >= quantized)
}

pub(super) fn vrb_to_prb(vrb: usize, resource_blocks: usize, interleaved: bool) -> usize {
    if !interleaved {
        return vrb;
    }
    // TS 38.211 §7.3.1.6: the final bundle maps to itself.
    let bundles = resource_blocks.div_ceil(2);
    let bundle = vrb / 2;
    if bundle + 1 == bundles {
        return vrb;
    }
    2 * ((bundle % 2) * (bundles / 2) + bundle / 2) + vrb % 2
}

pub(super) fn pdsch_llrs(slot: &DownlinkSlot<'_>, dci: &Dci, rnti: u16) -> Option<Vec<Vec<f32>>> {
    let iq = slot.iq;
    let first_tone_hz = slot.first_tone_hz;
    let scs_hz = slot.scs_hz;
    let slot_cp_start = slot.occasion.start;
    let slot_index = slot.occasion.index;
    let pci = slot.pci;
    let coreset_first_symbol = usize::from(slot.candidate.search_space.first_symbol);
    let coreset_symbols = usize::from(slot.candidate.coreset.symbols);
    let resource_blocks = slot.candidate.coreset.resource_blocks;
    let dmrs_type_a_position = slot.dmrs_type_a_position;
    let receiver_hz = slot.candidate.coreset.lowest_subcarrier_hz as f64 - first_tone_hz;
    let starts = symbol_useful_starts(slot_cp_start, scs_hz, slot_index * 14);
    let tone_count = usize::from(resource_blocks) * 12;
    let reference_symbols = reference_symbols(dci, dmrs_type_a_position);
    let physical_rbs: Vec<_> = (dci.rb_start..dci.rb_start + dci.rb_length)
        .map(|vrb| vrb_to_prb(vrb, usize::from(resource_blocks), dci.vrb_interleaved))
        .collect();
    let mut channels = Vec::new();
    for &symbol in &reference_symbols {
        let tones = extract_symbol(iq, first_tone_hz, scs_hz, starts[symbol], tone_count)?;
        let sequence = dmrs_reference(pci, slot_index, symbol, tone_count / 2);
        let mut estimates = Vec::with_capacity(physical_rbs.len() * 12);
        for &rb in &physical_rbs {
            let pilot: Vec<_> = (rb * 6..(rb + 1) * 6)
                .map(|k| tones[2 * k] * sequence[k].conj())
                .collect();
            for i in 0..6 {
                estimates.push(pilot[i]);
                estimates.push((pilot[i] + pilot[(i + 1).min(5)]) * 0.5);
            }
        }
        channels.push(estimates);
    }
    let mut data = Vec::new();
    for (symbol, &useful_start) in starts
        .iter()
        .enumerate()
        .skip(dci.start_symbol)
        .take(dci.symbol_length)
    {
        if (coreset_first_symbol..coreset_first_symbol + coreset_symbols).contains(&symbol) {
            continue;
        }
        let is_reference = reference_symbols.contains(&symbol);
        if is_reference && dci.symbol_length != 2 {
            continue;
        }
        let tones = extract_symbol(iq, first_tone_hz, scs_hz, useful_start, tone_count)?;
        let nearest = reference_symbols
            .iter()
            .enumerate()
            .min_by_key(|&(_, r)| r.abs_diff(symbol))?
            .0;
        let values = physical_rbs
            .iter()
            .enumerate()
            .flat_map(|(i, &rb)| {
                (0..12)
                    .filter(move |k| !is_reference || k % 2 == 1)
                    .map(|k| tones[rb * 12 + k] * channels[nearest][i * 12 + k].conj())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        data.push((symbol, nearest, values));
    }
    let slopes = phase_rates(&reference_symbols, &channels, &starts, receiver_hz, scs_hz);
    let scrambling: Vec<_> = gold(u32::from(rnti) * 32768 + u32::from(pci))
        .take(data.iter().map(|(_, _, tones)| 2 * tones.len()).sum())
        .collect();
    Some(
        slopes
            .into_iter()
            .map(|rate| {
                let mut llrs = Vec::with_capacity(scrambling.len());
                for (symbol, nearest, tones) in &data {
                    let dt = (starts[*symbol] - starts[reference_symbols[*nearest]])
                        / f64::from(SAMPLE_RATE);
                    let rot = Complex32::from_polar(1.0, (-TAU * rate * dt).rem_euclid(TAU) as f32);
                    for sample in tones {
                        let value = sample * rot;
                        llrs.extend([value.re, value.im]);
                    }
                }
                for (llr, bit) in llrs.iter_mut().zip(&scrambling) {
                    if *bit == 1 {
                        *llr = -*llr;
                    }
                }
                llrs
            })
            .collect(),
    )
}

fn phase_rates(
    symbols: &[usize],
    channels: &[Vec<Complex32>],
    starts: &[f64],
    receiver_hz: f64,
    scs_hz: u32,
) -> Vec<f64> {
    // A complex baseband recording retains the OFDM symbol phase resets (TS
    // 38.211 §5.4). Fit their phase progression against measured DM-RS pairs.
    // A pilot spacing of several symbols admits phase aliases; the transport
    // CRC decides between physically indistinguishable fits.
    if symbols.len() < 2 {
        return vec![-receiver_hz, 0.0];
    }
    let first = symbols[0];
    let measured: Vec<_> = symbols
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, &s)| {
            let correlation: Complex32 = channels[i]
                .iter()
                .zip(&channels[0])
                .map(|(l, r)| l * r.conj())
                .sum();
            (
                (starts[s] - starts[first]) / f64::from(SAMPLE_RATE),
                f64::from(correlation.arg()),
            )
        })
        .collect();
    let (dt, angle) = measured[0];
    let mut rates = Vec::new();
    for base in [-receiver_hz, 0.0] {
        let branch = (base * dt - angle / TAU).round() as i64;
        let span = (0.5 * f64::from(scs_hz) * dt).ceil() as i64;
        for n in branch - span..=branch + span {
            let rate = (angle / TAU + n as f64) / dt;
            let error = measured
                .iter()
                .map(|&(t, phase)| 1.0 - (phase - TAU * rate * t).cos())
                .sum::<f64>();
            rates.push((rate, error, (rate - base).abs()));
        }
    }
    rates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let best = rates[0].1;
    rates.retain(|r| r.1 < best + 0.12);
    rates.sort_by(|a, b| a.2.total_cmp(&b.2));
    rates.into_iter().map(|r| r.0).collect()
}

const LIFTING_SIZES: [usize; 51] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 26, 28, 30, 32, 36, 40, 44,
    48, 52, 56, 60, 64, 72, 80, 88, 96, 104, 112, 120, 128, 144, 160, 176, 192, 208, 224, 240, 256,
    288, 320, 352, 384,
];

fn crc16_nr(bits: &[u8]) -> u16 {
    let mut crc = 0_u16;
    for &bit in bits {
        let feedback = (crc >> 15) ^ u16::from(bit & 1);
        crc <<= 1;
        if feedback != 0 {
            crc ^= 0x1021;
        }
    }
    crc
}

pub(super) fn decode_pdsch_transport(
    llrs: &[f32],
    transport_bits: usize,
    rv: usize,
) -> Option<Vec<u8>> {
    if transport_bits == 0 || transport_bits > 3824 || !llrs.len().is_multiple_of(2) {
        return None;
    }
    // Undo Qm=2 bit interleaving: f_{i+2j} = e_{i*E/2 + j}.
    let e_count = llrs.len();
    let mut e = vec![0.0_f32; e_count];
    for j in 0..e_count / 2 {
        for i in 0..2 {
            e[i * (e_count / 2) + j] = llrs[i + j * 2];
        }
    }
    let b = transport_bits + 16;
    let k_b = if b > 640 {
        10
    } else if b > 560 {
        9
    } else if b > 192 {
        8
    } else {
        6
    };
    let lifting = LIFTING_SIZES.iter().copied().find(|&z| k_b * z >= b)?;
    let k = 10 * lifting;
    let n = 50 * lifting;
    let k0 = match rv {
        0 => 0,
        1 => (13 * n / (50 * lifting)) * lifting,
        2 => (25 * n / (50 * lifting)) * lifting,
        3 => (43 * n / (50 * lifting)) * lifting,
        _ => return None,
    };
    // d positions 0..(K-2Z) carry systematic c_{2Z..K}; filler systematic
    // bits c_{B..K} are <NULL> and skipped by bit selection.
    let systematic_visible = k - 2 * lifting;
    let is_null = |d_index: usize| d_index < systematic_visible && d_index + 2 * lifting >= b;
    let mut mother = vec![0.0_f32; n];
    let mut selected = 0_usize;
    let mut j = 0_usize;
    while selected < e.len() {
        let position = (k0 + j) % n;
        j += 1;
        if is_null(position) {
            continue;
        }
        mother[position] += e[selected];
        selected += 1;
    }
    let reliable = mother.iter().map(|v| v.abs()).fold(1.0_f32, f32::max) * 32.0;
    for (position, llr) in mother.iter_mut().enumerate() {
        if is_null(position) {
            *llr = reliable;
        }
    }
    let decoded = crate::nr::ldpc::decode_bg2(&mother, lifting, 25)?;
    let payload = decoded.get(..b)?;
    let (transport, received_crc) = payload.split_at(transport_bits);
    let received_crc = received_crc
        .iter()
        .fold(0_u16, |value, &bit| (value << 1) | u16::from(bit));
    if crc16_nr(transport) != received_crc {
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
