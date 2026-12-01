//! Generic NR polar decoding for downlink control information.
//!
//! Mother-code length, frozen-set construction, sub-block interleaving and
//! bit selection follow [TS 38.212 v17.8.0] §§5.3.1 and 5.4.1. DCI uses
//! `n_max = 9`, input interleaving, and no parity-check bits (§7.3.3).
//!
//! [TS 38.212 v17.8.0]: https://www.etsi.org/deliver/etsi_ts/138200_138299/138212/17.08.00_60/ts_138212v170800p.pdf

include!("polar_tables.inc");

const CRC24C_POLYNOMIAL: u32 = 0x01b2_b117;
const SUBBLOCK_PATTERN: [usize; 32] = [
    0, 1, 2, 4, 3, 5, 6, 7, 8, 16, 9, 17, 10, 18, 11, 19, 12, 20, 13, 21, 14, 22, 15, 23, 24, 25,
    26, 28, 27, 29, 30, 31,
];

fn ceil_log2(value: usize) -> usize {
    if value <= 1 {
        0
    } else {
        (usize::BITS - (value - 1).leading_zeros()) as usize
    }
}

/// Mother polar code length for payload `k` and rate-matched length `e`.
pub(super) fn mother_length(k: usize, e: usize) -> Option<usize> {
    if k == 0 || e == 0 || k > e {
        return None;
    }
    let ceil = ceil_log2(e);
    let n1 = if 8 * e <= 9 * (1_usize << (ceil - 1)) && 16 * k < 9 * e {
        ceil - 1
    } else {
        ceil
    };
    let n2 = ceil_log2(k * 8);
    let n = n1.min(n2).clamp(5, 9);
    Some(1 << n)
}

fn subblock_index(n: usize, mother: usize) -> usize {
    let i = 32 * n / mother;
    SUBBLOCK_PATTERN[i] * (mother / 32) + n % (mother / 32)
}

fn ceil_div(numerator: usize, denominator: usize) -> usize {
    numerator.div_ceil(denominator)
}

/// Information-bit positions in ascending index order for `(k, e)`.
pub(super) fn information_positions(k: usize, e: usize) -> Option<Vec<usize>> {
    let mother = mother_length(k, e)?;
    let sequence: Vec<usize> = POLAR_SEQUENCE
        .iter()
        .map(|&position| usize::from(position))
        .filter(|&position| position < mother)
        .collect();
    let mut temporary_frozen = vec![false; mother];
    if e < mother {
        if 16 * k <= 7 * e {
            for n in 0..(mother - e) {
                temporary_frozen[subblock_index(n, mother)] = true;
            }
            let extra = if 4 * e >= 3 * mother {
                ceil_div(3 * mother - 2 * e, 4)
            } else {
                ceil_div(9 * mother - 4 * e, 16)
            };
            for position in temporary_frozen.iter_mut().take(extra) {
                *position = true;
            }
        } else {
            for n in e..mother {
                temporary_frozen[subblock_index(n, mother)] = true;
            }
        }
    }
    let candidates: Vec<usize> = sequence
        .into_iter()
        .filter(|&position| !temporary_frozen[position])
        .collect();
    if candidates.len() < k {
        return None;
    }
    let mut positions: Vec<usize> = candidates[candidates.len() - k..].to_vec();
    positions.sort_unstable();
    Some(positions)
}

fn input_interleaver(k: usize) -> Vec<usize> {
    let offset = INPUT_INTERLEAVER_MAX.len() - k;
    INPUT_INTERLEAVER_MAX
        .iter()
        .filter(|&&value| value >= offset)
        .map(|&value| value - offset)
        .collect()
}

fn rate_dematch(llrs: &[f32], k: usize, mother: usize) -> Vec<f64> {
    let e = llrs.len();
    let mut dematched = vec![0.0_f64; mother];
    let puncturing = e < mother && 16 * k <= 7 * e;
    let shortening = e < mother && !puncturing;
    if shortening {
        for y_index in e..mother {
            dematched[subblock_index(y_index, mother)] = 10_000.0;
        }
    }
    for (index, &llr) in llrs.iter().enumerate() {
        let y_index = if e >= mother {
            index % mother
        } else if puncturing {
            index + mother - e
        } else {
            index
        };
        dematched[subblock_index(y_index, mother)] += f64::from(llr);
    }
    dematched
}

fn decode_node(
    llrs: &[f64],
    scratch: &mut [f64],
    start: usize,
    information: &[bool],
    partial_sums: &mut [u8],
    decisions: &mut [u8],
) {
    if llrs.len() == 1 {
        let bit = u8::from(information[start] && llrs[0] < 0.0);
        decisions[start] = bit;
        partial_sums[0] = bit;
        return;
    }
    let half = llrs.len() / 2;
    let (left, right) = llrs.split_at(half);
    let (child, child_scratch) = scratch.split_at_mut(half);
    let (left_partial, right_partial) = partial_sums.split_at_mut(half);
    for (index, value) in child.iter_mut().enumerate() {
        let magnitude = left[index].abs().min(right[index].abs());
        *value = if left[index].is_sign_negative() == right[index].is_sign_negative() {
            magnitude
        } else {
            -magnitude
        };
    }
    decode_node(
        child,
        child_scratch,
        start,
        information,
        left_partial,
        decisions,
    );
    for (index, value) in child.iter_mut().enumerate() {
        let signed_left = if left_partial[index] == 0 {
            left[index]
        } else {
            -left[index]
        };
        *value = right[index] + signed_left;
    }
    decode_node(
        child,
        child_scratch,
        start + half,
        information,
        right_partial,
        decisions,
    );
    for (left_bit, &right_bit) in left_partial.iter_mut().zip(right_partial.iter()) {
        *left_bit ^= right_bit;
    }
}

/// Successive-cancellation decode of a DCI polar codeword. Positive LLRs
/// favor bit 0. Returns the `k` information bits in transmission order
/// (payload followed by RNTI-scrambled CRC), without checking the CRC.
pub(super) fn decode(llrs: &[f32], k: usize) -> Option<Vec<u8>> {
    if llrs.is_empty() || llrs.iter().any(|llr| !llr.is_finite()) {
        return None;
    }
    if llrs.iter().all(|&llr| llr == 0.0) {
        return None;
    }
    let mother = mother_length(k, llrs.len())?;
    let positions = information_positions(k, llrs.len())?;
    let mut information = vec![false; mother];
    for &position in &positions {
        information[position] = true;
    }
    let dematched = rate_dematch(llrs, k, mother);
    let mut decisions = vec![0_u8; mother];
    decode_node(
        &dematched,
        &mut vec![0.0; mother - 1],
        0,
        &information,
        &mut vec![0; mother],
        &mut decisions,
    );
    let interleaver = input_interleaver(k);
    if interleaver.len() != k {
        return None;
    }
    let mut attached = vec![0_u8; k];
    for (&position, &output) in positions.iter().zip(&interleaver) {
        attached[output] = decisions[position];
    }
    Some(attached)
}

/// Recover an RNTI from DCI bits whose last 16 CRC bits are RNTI-scrambled.
/// The first eight parity bits are unmasked and must still match, leaving an
/// 8-bit check on the recovered value.
pub(super) fn dci_recover_rnti(bits: &[u8]) -> Option<u16> {
    if bits.len() <= 24 {
        return None;
    }
    let (payload, parity) = bits.split_at(bits.len() - 24);
    let mut check = vec![1_u8; 24];
    check.extend_from_slice(payload);
    check.extend([0_u8; 24]);
    let expected = crc24c_remainder(&check);
    let received = parity
        .iter()
        .fold(0_u32, |value, &bit| (value << 1) | u32::from(bit & 1));
    if (expected >> 16) != (received >> 16) {
        return None;
    }
    Some(((expected ^ received) & 0xffff) as u16)
}

fn crc24c_remainder(bits: &[u8]) -> u32 {
    let mut remainder = 0_u32;
    for &bit in bits {
        remainder = (remainder << 1) | u32::from(bit & 1);
        if remainder & (1 << 24) != 0 {
            remainder ^= CRC24C_POLYNOMIAL;
        }
    }
    remainder
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(payload: &[u8], e: usize) -> Vec<f32> {
        let k = payload.len();
        let mother = mother_length(k, e).unwrap();
        let positions = information_positions(k, e).unwrap();
        let interleaver = input_interleaver(k);
        let mut u = vec![0_u8; mother];
        for (index, &position) in positions.iter().enumerate() {
            u[position] = payload[interleaver[index]];
        }
        // Polar transform G = F^{\otimes n}, F = [[1,0],[1,1]].
        let mut d = u.clone();
        let mut length = 1;
        while length < mother {
            for block in (0..mother).step_by(length * 2) {
                for offset in 0..length {
                    d[block + offset] ^= d[block + offset + length];
                }
            }
            length *= 2;
        }
        let y: Vec<u8> = (0..mother).map(|n| d[subblock_index(n, mother)]).collect();
        let puncturing = e < mother && 16 * k <= 7 * e;
        (0..e)
            .map(|index| {
                let y_index = if e >= mother {
                    index % mother
                } else if puncturing {
                    index + mother - e
                } else {
                    index
                };
                if y[y_index] == 0 { 6.0 } else { -6.0 }
            })
            .collect()
    }

    fn payload(k: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        (0..k)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 63) as u8
            })
            .collect()
    }

    #[test]
    fn mother_length_and_positions_match_pbch_specialization() {
        assert_eq!(mother_length(56, 864), Some(512));
        let positions = information_positions(56, 864).unwrap();
        assert_eq!(positions.len(), 56);
        assert_eq!(positions[0], 247);
        assert_eq!(*positions.last().unwrap(), 511);
    }

    #[test]
    fn recovers_dci_sized_payloads_in_all_rate_matching_modes() {
        for (k, e) in [(24, 288), (40, 432), (40, 144), (100, 200)] {
            let bits = payload(k, 0x5eed + k as u64);
            let llrs = encode(&bits, e);
            assert_eq!(
                decode(&llrs, k).as_deref(),
                Some(bits.as_slice()),
                "K={k} E={e}"
            );
        }
    }

    #[test]
    fn dci_crc_uses_leading_ones_and_rnti_mask() {
        let payload = [1_u8, 0, 1, 0, 0, 1, 0, 1];
        // Compute parity over leading ones + payload by polynomial division:
        // append 24 zeros and take the remainder.
        let mut check = vec![1_u8; 24];
        check.extend_from_slice(&payload);
        check.extend([0_u8; 24]);
        let parity = crc24c_remainder(&check);
        let mut attached = payload.to_vec();
        for shift in (0..24).rev() {
            attached.push(((parity >> shift) & 1) as u8);
        }
        for index in 8..24 {
            attached[payload.len() + index] ^= ((0xffff_u32 >> (23 - index)) & 1) as u8;
        }
        assert_eq!(dci_recover_rnti(&attached), Some(0xffff));
        assert_ne!(dci_recover_rnti(&attached), Some(0xfffe));
        attached[0] ^= 1;
        assert_ne!(dci_recover_rnti(&attached), Some(0xffff));
    }
}
