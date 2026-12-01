//! LTE turbo code-block decoding per 3GPP TS 36.212 clause 5.1.3.2.
//!
//! The constituent code is the 8-state recursive systematic convolutional
//! code with feedback polynomial `g0(D) = 1 + D^2 + D^3` and feedforward
//! polynomial `g1(D) = 1 + D + D^3`. The two constituents are coupled by
//! the quadratic permutation polynomial (QPP) internal interleaver
//! `Pi(i) = (f1 * i + f2 * i^2) mod K` from Table 5.1.3-3.
//!
//! LLR convention, matching the rest of the LTE code in this crate: a
//! positive LLR favors bit 0 and a negative LLR favors bit 1.
//!
//! Decoding is iterative Max-Log-MAP (BCJR) with extrinsic scaling by
//! [`EXTRINSIC_SCALE`]. The initial trellis state is fixed to zero, as in
//! the encoder. This code-block interface carries only the `K` systematic
//! and `K + K` parity LLRs of the information section, not the trellis
//! termination tail, so the final backward metrics are left free: every
//! end state starts the backward recursion with metric zero. That loses a
//! negligible amount of reliability on the last few bits relative to a
//! terminated trellis and keeps the interface tail-free.

/// One turbo code block: `K` systematic LLRs and the `K` parity LLRs of
/// each constituent encoder, in transmission order.
///
/// `parity1` belongs to the first (non-interleaved) constituent and
/// `parity2` to the second (QPP-interleaved) constituent. Positive LLRs
/// favor bit 0.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CodeBlock {
    pub systematic: Vec<f32>,
    pub parity1: Vec<f32>,
    pub parity2: Vec<f32>,
}

/// Extrinsic scaling for Max-Log-MAP; 0.75 is the usual compensation for
/// the max approximation's overconfident extrinsics.
const EXTRINSIC_SCALE: f32 = 0.75;

/// Metric used for unreachable trellis states.
const UNREACHABLE: f32 = -1.0e30;

/// Number of trellis states of each constituent encoder.
const STATES: usize = 8;

/// LTE CRC-24A low polynomial bits: `x^24 + x^23 + x^18 + x^17 + x^14 +
/// x^11 + x^10 + x^7 + x^6 + x^5 + x^4 + x^3 + x + 1` without the `x^24`
/// term (TS 36.212 clause 5.1.1).
const CRC24A_POLYNOMIAL: u32 = 0x86_4CFB;

/// LTE CRC-24B low polynomial bits: `x^24 + x^23 + x^6 + x^5 + x + 1`
/// without the `x^24` term (TS 36.212 clause 5.1.1).
#[allow(dead_code, reason = "used when multi-code-block segmentation lands")]
const CRC24B_POLYNOMIAL: u32 = 0x80_0063;

/// Table 5.1.3-3 of TS 36.212: `(K, f1, f2)` for every supported turbo
/// code-block size, in ascending `K` order (188 entries).
#[rustfmt::skip]
const INTERLEAVER_PARAMETERS: [(usize, usize, usize); 188] = [
    (40, 3, 10), (48, 7, 12), (56, 19, 42), (64, 7, 16),
    (72, 7, 18), (80, 11, 20), (88, 5, 22), (96, 11, 24),
    (104, 7, 26), (112, 41, 84), (120, 103, 90), (128, 15, 32),
    (136, 9, 34), (144, 17, 108), (152, 9, 38), (160, 21, 120),
    (168, 101, 84), (176, 21, 44), (184, 57, 46), (192, 23, 48),
    (200, 13, 50), (208, 27, 52), (216, 11, 36), (224, 27, 56),
    (232, 85, 58), (240, 29, 60), (248, 33, 62), (256, 15, 32),
    (264, 17, 198), (272, 33, 68), (280, 103, 210), (288, 19, 36),
    (296, 19, 74), (304, 37, 76), (312, 19, 78), (320, 21, 120),
    (328, 21, 82), (336, 115, 84), (344, 193, 86), (352, 21, 44),
    (360, 133, 90), (368, 81, 46), (376, 45, 94), (384, 23, 48),
    (392, 243, 98), (400, 151, 40), (408, 155, 102), (416, 25, 52),
    (424, 51, 106), (432, 47, 72), (440, 91, 110), (448, 29, 168),
    (456, 29, 114), (464, 247, 58), (472, 29, 118), (480, 89, 180),
    (488, 91, 122), (496, 157, 62), (504, 55, 84), (512, 31, 64),
    (528, 17, 66), (544, 35, 68), (560, 227, 420), (576, 65, 96),
    (592, 19, 74), (608, 37, 76), (624, 41, 234), (640, 39, 80),
    (656, 185, 82), (672, 43, 252), (688, 21, 86), (704, 155, 44),
    (720, 79, 120), (736, 139, 92), (752, 23, 94), (768, 217, 48),
    (784, 25, 98), (800, 17, 80), (816, 127, 102), (832, 25, 52),
    (848, 239, 106), (864, 17, 48), (880, 137, 110), (896, 215, 112),
    (912, 29, 114), (928, 15, 58), (944, 147, 118), (960, 29, 60),
    (976, 59, 122), (992, 65, 124), (1008, 55, 84), (1024, 31, 64),
    (1056, 17, 66), (1088, 171, 204), (1120, 67, 140), (1152, 35, 72),
    (1184, 19, 74), (1216, 39, 76), (1248, 19, 78), (1280, 199, 240),
    (1312, 21, 82), (1344, 211, 252), (1376, 21, 86), (1408, 43, 88),
    (1440, 149, 60), (1472, 45, 92), (1504, 49, 846), (1536, 71, 48),
    (1568, 13, 28), (1600, 17, 80), (1632, 25, 102), (1664, 183, 104),
    (1696, 55, 954), (1728, 127, 96), (1760, 27, 110), (1792, 29, 112),
    (1824, 29, 114), (1856, 57, 116), (1888, 45, 354), (1920, 31, 120),
    (1952, 59, 610), (1984, 185, 124), (2016, 113, 420), (2048, 31, 64),
    (2112, 17, 66), (2176, 171, 136), (2240, 209, 420), (2304, 253, 216),
    (2368, 367, 444), (2432, 265, 456), (2496, 181, 468), (2560, 39, 80),
    (2624, 27, 164), (2688, 127, 504), (2752, 143, 172), (2816, 43, 88),
    (2880, 29, 300), (2944, 45, 92), (3008, 157, 188), (3072, 47, 96),
    (3136, 13, 28), (3200, 111, 240), (3264, 443, 204), (3328, 51, 104),
    (3392, 51, 212), (3456, 451, 192), (3520, 257, 220), (3584, 57, 336),
    (3648, 313, 228), (3712, 271, 232), (3776, 179, 236), (3840, 331, 120),
    (3904, 363, 244), (3968, 375, 248), (4032, 127, 168), (4096, 31, 64),
    (4160, 33, 130), (4224, 43, 264), (4288, 33, 134), (4352, 477, 408),
    (4416, 35, 138), (4480, 233, 280), (4544, 357, 142), (4608, 337, 480),
    (4672, 37, 146), (4736, 71, 444), (4800, 71, 120), (4864, 37, 152),
    (4928, 39, 462), (4992, 127, 234), (5056, 39, 158), (5120, 39, 80),
    (5184, 31, 96), (5248, 113, 902), (5312, 41, 166), (5376, 251, 336),
    (5440, 43, 170), (5504, 21, 86), (5568, 43, 174), (5632, 45, 176),
    (5696, 45, 178), (5760, 161, 120), (5824, 89, 182), (5888, 323, 184),
    (5952, 47, 186), (6016, 23, 94), (6080, 47, 190), (6144, 263, 480),
];

/// The `(f1, f2)` QPP interleaver parameters for block size `k`, or
/// `None` when `k` is not a Table 5.1.3-3 size.
pub(crate) fn interleaver_parameters(k: usize) -> Option<(usize, usize)> {
    INTERLEAVER_PARAMETERS
        .binary_search_by_key(&k, |&(size, _, _)| size)
        .ok()
        .map(|index| {
            let (_, f1, f2) = INTERLEAVER_PARAMETERS[index];
            (f1, f2)
        })
}

/// The QPP permutation for block size `k`: entry `i` is
/// `Pi(i) = (f1 * i + f2 * i^2) mod K`, so interleaved position `i` holds
/// input bit `Pi(i)`. Returns `None` for an unsupported `k`.
pub(crate) fn qpp_permutation(k: usize) -> Option<Vec<usize>> {
    let (f1, f2) = interleaver_parameters(k)?;
    Some((0..k).map(|i| (f1 * i + f2 * i * i) % k).collect())
}

/// CRC-24A over `bits` in transmission order, initial register zero
/// (TS 36.212 clause 5.1.1). Bit 23 of the result is the first parity
/// bit `p0` and bit 0 is `p23`, so appending the 24 result bits
/// most-significant first yields a codeword divisible by the generator.
pub(crate) fn crc24a(bits: &[u8]) -> u32 {
    crc24(bits, CRC24A_POLYNOMIAL)
}

/// CRC-24B over `bits` in transmission order, initial register zero
/// (TS 36.212 clause 5.1.1). Bit ordering is as for [`crc24a`].
#[allow(dead_code, reason = "used when multi-code-block segmentation lands")]
pub(crate) fn crc24b(bits: &[u8]) -> u32 {
    crc24(bits, CRC24B_POLYNOMIAL)
}

fn crc24(bits: &[u8], polynomial: u32) -> u32 {
    let mut crc: u32 = 0;
    for &bit in bits {
        let feedback = (crc >> 23) ^ u32::from(bit & 1);
        crc = (crc << 1) & 0x00FF_FFFF;
        if feedback != 0 {
            crc ^= polynomial;
        }
    }
    crc
}

/// One constituent trellis step: from `state`, which holds the previous
/// feedback values `(w[k-1], w[k-2], w[k-3])` in bits 2, 1 and 0, and
/// input bit `u`, return `(next_state, parity)`.
///
/// The feedback value is `w = u ^ w[k-2] ^ w[k-3]` (from
/// `g0(D) = 1 + D^2 + D^3`) and the parity bit is
/// `w ^ w[k-1] ^ w[k-3]` (from `g1(D) = 1 + D + D^3`).
const fn transition(state: usize, u: u8) -> (usize, u8) {
    let w1 = ((state >> 2) & 1) as u8;
    let w2 = ((state >> 1) & 1) as u8;
    let w3 = (state & 1) as u8;
    let w = u ^ w2 ^ w3;
    let parity = w ^ w1 ^ w3;
    let next = ((w as usize) << 2) | ((w1 as usize) << 1) | (w2 as usize);
    (next, parity)
}

/// Branch metric for a transition emitting systematic bit `u` and parity
/// bit `p`, given the channel LLRs and the a-priori LLR for `u`. Each
/// term is `(1 - 2 * bit) * LLR / 2`, the bit-dependent part of the log
/// probability under the positive-favors-zero convention.
fn branch_metric(u: u8, p: u8, systematic: f32, parity: f32, apriori: f32) -> f32 {
    0.5 * (sign(u) * (systematic + apriori) + sign(p) * parity)
}

const fn sign(bit: u8) -> f32 {
    if bit == 0 { 1.0 } else { -1.0 }
}

/// Max-Log-MAP decoding of one constituent code. Returns the extrinsic
/// LLRs for the input bits, in the order `systematic` is presented.
fn constituent_extrinsic(systematic: &[f32], parity: &[f32], apriori: &[f32]) -> Vec<f32> {
    let k = systematic.len();
    // Forward metrics, renormalized per step by subtracting the maximum.
    let mut alpha = vec![[UNREACHABLE; STATES]; k + 1];
    alpha[0][0] = 0.0;
    for step in 0..k {
        let mut next = [UNREACHABLE; STATES];
        for (state, &state_metric) in alpha[step].iter().enumerate() {
            if state_metric == UNREACHABLE {
                continue;
            }
            for u in 0..=1u8 {
                let (next_state, p) = transition(state, u);
                let metric = state_metric
                    + branch_metric(u, p, systematic[step], parity[step], apriori[step]);
                if metric > next[next_state] {
                    next[next_state] = metric;
                }
            }
        }
        let peak = next.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for value in &mut next {
            if *value != UNREACHABLE {
                *value -= peak;
            }
        }
        alpha[step + 1] = next;
    }

    // Backward recursion, computing each bit's posterior on the way. The
    // final metrics are all zero: the end state is free (see module docs).
    let mut extrinsic = vec![0.0f32; k];
    let mut beta = [0.0f32; STATES];
    for step in (0..k).rev() {
        let mut best = [UNREACHABLE; 2];
        let mut previous_beta = [UNREACHABLE; STATES];
        for state in 0..STATES {
            for u in 0..=1u8 {
                let (next_state, p) = transition(state, u);
                let gamma = branch_metric(u, p, systematic[step], parity[step], apriori[step]);
                let backward = gamma + beta[next_state];
                if backward > previous_beta[state] {
                    previous_beta[state] = backward;
                }
                if alpha[step][state] != UNREACHABLE {
                    let total = alpha[step][state] + backward;
                    if total > best[u as usize] {
                        best[u as usize] = total;
                    }
                }
            }
        }
        let posterior = best[0] - best[1];
        extrinsic[step] = EXTRINSIC_SCALE * (posterior - systematic[step] - apriori[step]);
        let peak = previous_beta
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        for value in &mut previous_beta {
            if *value != UNREACHABLE {
                *value -= peak;
            }
        }
        beta = previous_beta;
    }
    extrinsic
}

/// Decode one turbo code block with `iterations` full iterations (each
/// runs both constituent decoders once), returning the `K` hard decision
/// bits.
///
/// Returns `None` when the three streams differ in length, the block
/// size is not a Table 5.1.3-3 size, any LLR is non-finite, or
/// `iterations` is zero.
pub(crate) fn decode_code_block(input: &CodeBlock, iterations: usize) -> Option<Vec<u8>> {
    let k = input.systematic.len();
    if iterations == 0 || input.parity1.len() != k || input.parity2.len() != k {
        return None;
    }
    let permutation = qpp_permutation(k)?;
    if input
        .systematic
        .iter()
        .chain(&input.parity1)
        .chain(&input.parity2)
        .any(|llr| !llr.is_finite())
    {
        return None;
    }

    // Systematic LLRs in interleaved order, for the second constituent.
    let interleaved_systematic: Vec<f32> = permutation
        .iter()
        .map(|&index| input.systematic[index])
        .collect();

    let mut apriori1 = vec![0.0f32; k];
    let mut extrinsic1 = vec![0.0f32; k];
    let mut extrinsic2 = vec![0.0f32; k]; // in natural order
    for _ in 0..iterations {
        extrinsic1 = constituent_extrinsic(&input.systematic, &input.parity1, &apriori1);
        let apriori2: Vec<f32> = permutation.iter().map(|&index| extrinsic1[index]).collect();
        let extrinsic2_interleaved =
            constituent_extrinsic(&interleaved_systematic, &input.parity2, &apriori2);
        for (position, &index) in permutation.iter().enumerate() {
            extrinsic2[index] = extrinsic2_interleaved[position];
        }
        apriori1.clone_from(&extrinsic2);
    }

    Some(
        (0..k)
            .map(|index| {
                let total = input.systematic[index] + extrinsic1[index] + extrinsic2[index];
                u8::from(total < 0.0)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random bits (xorshift64), fixed per seed.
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

    /// Independent RSC encoder written as an explicit shift register.
    /// `reg` holds the past feedback values `[w[k-1], w[k-2], w[k-3]]`;
    /// the feedback `w = u ^ w[k-2] ^ w[k-3]` realizes
    /// `g0(D) = 1 + D^2 + D^3` and the parity `w ^ w[k-1] ^ w[k-3]`
    /// realizes `g1(D) = 1 + D + D^3`.
    fn rsc_parity(bits: &[u8]) -> Vec<u8> {
        let mut reg = [0u8; 3];
        bits.iter()
            .map(|&u| {
                let w = u ^ reg[1] ^ reg[2];
                let parity = w ^ reg[0] ^ reg[2];
                reg = [w, reg[0], reg[1]];
                parity
            })
            .collect()
    }

    fn encode(bits: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let permutation = qpp_permutation(bits.len()).expect("supported K");
        let interleaved: Vec<u8> = permutation.iter().map(|&i| bits[i]).collect();
        (rsc_parity(bits), rsc_parity(&interleaved))
    }

    fn to_llrs(bits: &[u8], magnitude: f32) -> Vec<f32> {
        bits.iter()
            .map(|&bit| if bit == 0 { magnitude } else { -magnitude })
            .collect()
    }

    fn perfect_block(bits: &[u8], magnitude: f32) -> CodeBlock {
        let (parity1, parity2) = encode(bits);
        CodeBlock {
            systematic: to_llrs(bits, magnitude),
            parity1: to_llrs(&parity1, magnitude),
            parity2: to_llrs(&parity2, magnitude),
        }
    }

    #[test]
    fn table_has_188_entries_and_every_qpp_is_a_permutation() {
        assert_eq!(INTERLEAVER_PARAMETERS.len(), 188);
        assert_eq!(INTERLEAVER_PARAMETERS[0], (40, 3, 10));
        assert_eq!(INTERLEAVER_PARAMETERS[187], (6144, 263, 480));
        for &(k, f1, f2) in &INTERLEAVER_PARAMETERS {
            assert_eq!(interleaver_parameters(k), Some((f1, f2)), "K={k}");
            let permutation = qpp_permutation(k).expect("supported K");
            let mut seen = vec![false; k];
            for (i, &pi) in permutation.iter().enumerate() {
                assert_eq!(pi, (f1 * i + f2 * i * i) % k, "K={k} i={i}");
                assert!(!seen[pi], "K={k}: index {pi} repeated");
                seen[pi] = true;
            }
        }
        assert_eq!(interleaver_parameters(0), None);
        assert_eq!(interleaver_parameters(41), None);
        assert_eq!(interleaver_parameters(6145), None);
        assert_eq!(qpp_permutation(100), None);
    }

    #[test]
    fn perfect_llrs_recover_exactly_for_small_and_large_k() {
        for (k, seed) in [
            (40usize, 0x1234u64),
            (256, 0x9E37),
            (1024, 0xDEAD),
            (6144, 0xBEEF),
        ] {
            let bits = payload(k, seed);
            let block = perfect_block(&bits, 8.0);
            assert_eq!(
                decode_code_block(&block, 6).as_deref(),
                Some(bits.as_slice()),
                "K={k}"
            );
        }
    }

    #[test]
    fn noisy_llrs_recover_after_flips_and_weakening() {
        for (k, seed) in [(40usize, 0x42u64), (512, 0x77), (2048, 0x99)] {
            let bits = payload(k, seed);
            let mut block = perfect_block(&bits, 3.0);
            // Weaken every LLR and flip a sparse set outright.
            for llr in block
                .systematic
                .iter_mut()
                .chain(&mut block.parity1)
                .chain(&mut block.parity2)
            {
                *llr *= 0.6;
            }
            let flips = (k / 37).max(1);
            for j in 0..flips {
                let index = (j * 37 + 5) % k;
                block.systematic[index] = -block.systematic[index] * 0.5;
                block.parity1[(index + 1) % k] = -block.parity1[(index + 1) % k] * 0.5;
                block.parity2[(index + 2) % k] = -block.parity2[(index + 2) % k] * 0.5;
            }
            assert_eq!(
                decode_code_block(&block, 10).as_deref(),
                Some(bits.as_slice()),
                "K={k}"
            );
        }
    }

    #[test]
    fn rejects_invalid_blocks() {
        let bits = payload(40, 7);
        let valid = perfect_block(&bits, 4.0);
        assert!(decode_code_block(&valid, 4).is_some());

        assert_eq!(decode_code_block(&valid, 0), None, "zero iterations");

        let mut short = valid.clone();
        short.parity1.pop();
        assert_eq!(decode_code_block(&short, 4), None, "length mismatch");

        let unsupported = CodeBlock {
            systematic: vec![1.0; 41],
            parity1: vec![1.0; 41],
            parity2: vec![1.0; 41],
        };
        assert_eq!(decode_code_block(&unsupported, 4), None, "unsupported K");

        let empty = CodeBlock {
            systematic: Vec::new(),
            parity1: Vec::new(),
            parity2: Vec::new(),
        };
        assert_eq!(decode_code_block(&empty, 4), None, "empty block");

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut block = valid.clone();
            block.parity2[3] = bad;
            assert_eq!(decode_code_block(&block, 4), None, "non-finite {bad}");
        }
    }

    /// Remainder of `bits * x^24` divided by the 25-bit generator, by
    /// direct polynomial long division over GF(2) — independent of the
    /// LFSR loop in [`crc24`].
    fn crc_by_division(bits: &[u8], generator: u32) -> u32 {
        let mut work: Vec<u8> = bits.to_vec();
        work.resize(bits.len() + 24, 0);
        let gen_bits: Vec<u8> = (0..25)
            .map(|i| ((generator >> (24 - i)) & 1) as u8)
            .collect();
        for i in 0..bits.len() {
            if work[i] == 1 {
                for (j, &g) in gen_bits.iter().enumerate() {
                    work[i + j] ^= g;
                }
            }
        }
        work[bits.len()..]
            .iter()
            .fold(0u32, |acc, &bit| (acc << 1) | u32::from(bit))
    }

    #[test]
    fn crc24_matches_polynomial_long_division_and_zero_residue() {
        assert_eq!(crc24a(&[]), 0);
        assert_eq!(crc24b(&[]), 0);
        // Full 25-bit generators, from TS 36.212 clause 5.1.1.
        let gen_a = (1 << 24) | CRC24A_POLYNOMIAL;
        let gen_b = (1 << 24) | CRC24B_POLYNOMIAL;
        let cases: Vec<Vec<u8>> = vec![
            vec![1],
            vec![1, 0, 1, 1, 0, 0, 1, 0],
            payload(40, 3),
            payload(150, 11),
        ];
        for bits in &cases {
            assert_eq!(
                crc24a(bits),
                crc_by_division(bits, gen_a),
                "CRC-24A {bits:?}"
            );
            assert_eq!(
                crc24b(bits),
                crc_by_division(bits, gen_b),
                "CRC-24B {bits:?}"
            );
            // Appending the parity bits MSB-first yields zero residue,
            // checked both by the CRC itself and by long division of the
            // appended codeword (without the x^24 augmentation).
            for (crc, generator, compute) in [
                (crc24a(bits), gen_a, crc24a as fn(&[u8]) -> u32),
                (crc24b(bits), gen_b, crc24b as fn(&[u8]) -> u32),
            ] {
                let mut codeword = bits.clone();
                codeword.extend((0..24).map(|i| ((crc >> (23 - i)) & 1) as u8));
                assert_eq!(compute(&codeword), 0);
                let mut work = codeword.clone();
                let gen_bits: Vec<u8> = (0..25)
                    .map(|i| ((generator >> (24 - i)) & 1) as u8)
                    .collect();
                for i in 0..bits.len() {
                    if work[i] == 1 {
                        for (j, &g) in gen_bits.iter().enumerate() {
                            work[i + j] ^= g;
                        }
                    }
                }
                assert!(work.iter().all(|&bit| bit == 0), "nonzero residue");
            }
        }
        // The two polynomials genuinely differ on a nontrivial input.
        assert_ne!(crc24a(&payload(40, 3)), crc24b(&payload(40, 3)));
    }
}
