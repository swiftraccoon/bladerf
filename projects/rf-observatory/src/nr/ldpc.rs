//! NR LDPC code-block decoding for base graph 2.
//!
//! [TS 38.212 v17.8.0] §5.3.2 specifies the quasi-cyclic LDPC coding,
//! Table 5.3.2-1 the lifting-size sets and Table 5.3.2-3 the base graph 2
//! shift coefficients transcribed below. Base graph selection is specified
//! in §§6.2.2 and 7.2.2, and code-block segmentation sizes in §5.2.2.
//!
//! This module decodes one code block only. Rate de-matching, filler-bit
//! handling (§5.2.2 inserts `<NULL>` filler bits in the last systematic
//! positions), code-block CRC checking and transport-block reassembly are
//! the caller's responsibility. In particular, because the all-zero word
//! is a valid codeword, callers must not treat a successful decode as
//! evidence that a code block was present without the code-block or
//! transport-block CRC.
//!
//! [TS 38.212 v17.8.0]: https://www.etsi.org/deliver/etsi_ts/138200_138299/138212/17.08.00_60/ts_138212v170800p.pdf

/// Block rows (`42`) and block columns (`52`) of base graph 2.
const BG2_ROWS: usize = 42;
const BG2_COLS: usize = 52;
/// Systematic block columns of base graph 2: `K = 10 * Z`, TS 38.212 §5.2.2.
const SYSTEMATIC_COLS: usize = 10;
/// Systematic block columns punctured by §5.3.2 step 2 (`2 * Z` bits).
const PUNCTURED_COLS: usize = 2;
/// Transmitted block columns of the mother codeword: `N = 50 * Z`.
const MOTHER_COLS: usize = BG2_COLS - PUNCTURED_COLS;
/// Fraction of the median non-zero channel magnitude used as the min-sum
/// offset, so the offset follows the caller's unspecified LLR scaling.
const OFFSET_FRACTION: f64 = 0.2;

/// Table 5.3.2-1: sets of lifting sizes `Z`, indexed by set index `iLS`.
const LIFTING_SETS: [&[usize]; 8] = [
    &[2, 4, 8, 16, 32, 64, 128, 256],
    &[3, 6, 12, 24, 48, 96, 192, 384],
    &[5, 10, 20, 40, 80, 160, 320],
    &[7, 14, 28, 56, 112, 224],
    &[9, 18, 36, 72, 144, 288],
    &[11, 22, 44, 88, 176, 352],
    &[13, 26, 52, 104, 208],
    &[15, 30, 60, 120, 240],
];

/// Table 5.3.2-3: non-zero base-graph entries as `(row i, column j, V)`,
/// where `V` holds the shift value `V(i, j)` for each set index `iLS` and
/// the lifted shift is `P(i, j) = V(i, j) mod Z`. Sorted by `(i, j)`.
///
/// Transcribed programmatically from the `pdftotext -bbox-layout`
/// extraction of ETSI TS 138 212 V17.8.0, printed pages 25-26.
const BG2_ENTRIES: [(u8, u8, [u16; 8]); 197] = [
    (0, 0, [9, 174, 0, 72, 3, 156, 143, 145]),
    (0, 1, [117, 97, 0, 110, 26, 143, 19, 131]),
    (0, 2, [204, 166, 0, 23, 53, 14, 176, 71]),
    (0, 3, [26, 66, 0, 181, 35, 3, 165, 21]),
    (0, 6, [189, 71, 0, 95, 115, 40, 196, 23]),
    (0, 9, [205, 172, 0, 8, 127, 123, 13, 112]),
    (0, 10, [0, 0, 0, 1, 0, 0, 0, 1]),
    (0, 11, [0, 0, 0, 0, 0, 0, 0, 0]),
    (1, 0, [167, 27, 137, 53, 19, 17, 18, 142]),
    (1, 3, [166, 36, 124, 156, 94, 65, 27, 174]),
    (1, 4, [253, 48, 0, 115, 104, 63, 3, 183]),
    (1, 5, [125, 92, 0, 156, 66, 1, 102, 27]),
    (1, 6, [226, 31, 88, 115, 84, 55, 185, 96]),
    (1, 7, [156, 187, 0, 200, 98, 37, 17, 23]),
    (1, 8, [224, 185, 0, 29, 69, 171, 14, 9]),
    (1, 9, [252, 3, 55, 31, 50, 133, 180, 167]),
    (1, 11, [0, 0, 0, 0, 0, 0, 0, 0]),
    (1, 12, [0, 0, 0, 0, 0, 0, 0, 0]),
    (2, 0, [81, 25, 20, 152, 95, 98, 126, 74]),
    (2, 1, [114, 114, 94, 131, 106, 168, 163, 31]),
    (2, 3, [44, 117, 99, 46, 92, 107, 47, 3]),
    (2, 4, [52, 110, 9, 191, 110, 82, 183, 53]),
    (2, 8, [240, 114, 108, 91, 111, 142, 132, 155]),
    (2, 10, [1, 1, 1, 0, 1, 1, 1, 0]),
    (2, 12, [0, 0, 0, 0, 0, 0, 0, 0]),
    (2, 13, [0, 0, 0, 0, 0, 0, 0, 0]),
    (3, 1, [8, 136, 38, 185, 120, 53, 36, 239]),
    (3, 2, [58, 175, 15, 6, 121, 174, 48, 171]),
    (3, 4, [158, 113, 102, 36, 22, 174, 18, 95]),
    (3, 5, [104, 72, 146, 124, 4, 127, 111, 110]),
    (3, 6, [209, 123, 12, 124, 73, 17, 203, 159]),
    (3, 7, [54, 118, 57, 110, 49, 89, 3, 199]),
    (3, 8, [18, 28, 53, 156, 128, 17, 191, 43]),
    (3, 9, [128, 186, 46, 133, 79, 105, 160, 75]),
    (3, 10, [0, 0, 0, 1, 0, 0, 0, 1]),
    (3, 13, [0, 0, 0, 0, 0, 0, 0, 0]),
    (4, 0, [179, 72, 0, 200, 42, 86, 43, 29]),
    (4, 1, [214, 74, 136, 16, 24, 67, 27, 140]),
    (4, 11, [71, 29, 157, 101, 51, 83, 117, 180]),
    (4, 14, [0, 0, 0, 0, 0, 0, 0, 0]),
    (5, 0, [231, 10, 0, 185, 40, 79, 136, 121]),
    (5, 1, [41, 44, 131, 138, 140, 84, 49, 41]),
    (5, 5, [194, 121, 142, 170, 84, 35, 36, 169]),
    (5, 7, [159, 80, 141, 219, 137, 103, 132, 88]),
    (5, 11, [103, 48, 64, 193, 71, 60, 62, 207]),
    (5, 15, [0, 0, 0, 0, 0, 0, 0, 0]),
    (6, 0, [155, 129, 0, 123, 109, 47, 7, 137]),
    (6, 5, [228, 92, 124, 55, 87, 154, 34, 72]),
    (6, 7, [45, 100, 99, 31, 107, 10, 198, 172]),
    (6, 9, [28, 49, 45, 222, 133, 155, 168, 124]),
    (6, 11, [158, 184, 148, 209, 139, 29, 12, 56]),
    (6, 16, [0, 0, 0, 0, 0, 0, 0, 0]),
    (7, 1, [129, 80, 0, 103, 97, 48, 163, 86]),
    (7, 5, [147, 186, 45, 13, 135, 125, 78, 186]),
    (7, 7, [140, 16, 148, 105, 35, 24, 143, 87]),
    (7, 11, [3, 102, 96, 150, 108, 47, 107, 172]),
    (7, 13, [116, 143, 78, 181, 65, 55, 58, 154]),
    (7, 17, [0, 0, 0, 0, 0, 0, 0, 0]),
    (8, 0, [142, 118, 0, 147, 70, 53, 101, 176]),
    (8, 1, [94, 70, 65, 43, 69, 31, 177, 169]),
    (8, 12, [230, 152, 87, 152, 88, 161, 22, 225]),
    (8, 18, [0, 0, 0, 0, 0, 0, 0, 0]),
    (9, 1, [203, 28, 0, 2, 97, 104, 186, 167]),
    (9, 8, [205, 132, 97, 30, 40, 142, 27, 238]),
    (9, 10, [61, 185, 51, 184, 24, 99, 205, 48]),
    (9, 11, [247, 178, 85, 83, 49, 64, 81, 68]),
    (9, 19, [0, 0, 0, 0, 0, 0, 0, 0]),
    (10, 0, [11, 59, 0, 174, 46, 111, 125, 38]),
    (10, 1, [185, 104, 17, 150, 41, 25, 60, 217]),
    (10, 6, [0, 22, 156, 8, 101, 174, 177, 208]),
    (10, 7, [117, 52, 20, 56, 96, 23, 51, 232]),
    (10, 20, [0, 0, 0, 0, 0, 0, 0, 0]),
    (11, 0, [11, 32, 0, 99, 28, 91, 39, 178]),
    (11, 7, [236, 92, 7, 138, 30, 175, 29, 214]),
    (11, 9, [210, 174, 4, 110, 116, 24, 35, 168]),
    (11, 13, [56, 154, 2, 99, 64, 141, 8, 51]),
    (11, 21, [0, 0, 0, 0, 0, 0, 0, 0]),
    (12, 1, [63, 39, 0, 46, 33, 122, 18, 124]),
    (12, 3, [111, 93, 113, 217, 122, 11, 155, 122]),
    (12, 11, [14, 11, 48, 109, 131, 4, 49, 72]),
    (12, 22, [0, 0, 0, 0, 0, 0, 0, 0]),
    (13, 0, [83, 49, 0, 37, 76, 29, 32, 48]),
    (13, 1, [2, 125, 112, 113, 37, 91, 53, 57]),
    (13, 8, [38, 35, 102, 143, 62, 27, 95, 167]),
    (13, 13, [222, 166, 26, 140, 47, 127, 186, 219]),
    (13, 23, [0, 0, 0, 0, 0, 0, 0, 0]),
    (14, 1, [115, 19, 0, 36, 143, 11, 91, 82]),
    (14, 6, [145, 118, 138, 95, 51, 145, 20, 232]),
    (14, 11, [3, 21, 57, 40, 130, 8, 52, 204]),
    (14, 13, [232, 163, 27, 116, 97, 166, 109, 162]),
    (14, 24, [0, 0, 0, 0, 0, 0, 0, 0]),
    (15, 0, [51, 68, 0, 116, 139, 137, 174, 38]),
    (15, 10, [175, 63, 73, 200, 96, 103, 108, 217]),
    (15, 11, [213, 81, 99, 110, 128, 40, 102, 157]),
    (15, 25, [0, 0, 0, 0, 0, 0, 0, 0]),
    (16, 1, [203, 87, 0, 75, 48, 78, 125, 170]),
    (16, 9, [142, 177, 79, 158, 9, 158, 31, 23]),
    (16, 11, [8, 135, 111, 134, 28, 17, 54, 175]),
    (16, 12, [242, 64, 143, 97, 8, 165, 176, 202]),
    (16, 26, [0, 0, 0, 0, 0, 0, 0, 0]),
    (17, 1, [254, 158, 0, 48, 120, 134, 57, 196]),
    (17, 5, [124, 23, 24, 132, 43, 23, 201, 173]),
    (17, 11, [114, 9, 109, 206, 65, 62, 142, 195]),
    (17, 12, [64, 6, 18, 2, 42, 163, 35, 218]),
    (17, 27, [0, 0, 0, 0, 0, 0, 0, 0]),
    (18, 0, [220, 186, 0, 68, 17, 173, 129, 128]),
    (18, 6, [194, 6, 18, 16, 106, 31, 203, 211]),
    (18, 7, [50, 46, 86, 156, 142, 22, 140, 210]),
    (18, 28, [0, 0, 0, 0, 0, 0, 0, 0]),
    (19, 0, [87, 58, 0, 35, 79, 13, 110, 39]),
    (19, 1, [20, 42, 158, 138, 28, 135, 124, 84]),
    (19, 10, [185, 156, 154, 86, 41, 145, 52, 88]),
    (19, 29, [0, 0, 0, 0, 0, 0, 0, 0]),
    (20, 1, [26, 76, 0, 6, 2, 128, 196, 117]),
    (20, 4, [105, 61, 148, 20, 103, 52, 35, 227]),
    (20, 11, [29, 153, 104, 141, 78, 173, 114, 6]),
    (20, 30, [0, 0, 0, 0, 0, 0, 0, 0]),
    (21, 0, [76, 157, 0, 80, 91, 156, 10, 238]),
    (21, 8, [42, 175, 17, 43, 75, 166, 122, 13]),
    (21, 13, [210, 67, 33, 81, 81, 40, 23, 11]),
    (21, 31, [0, 0, 0, 0, 0, 0, 0, 0]),
    (22, 1, [222, 20, 0, 49, 54, 18, 202, 195]),
    (22, 2, [63, 52, 4, 1, 132, 163, 126, 44]),
    (22, 32, [0, 0, 0, 0, 0, 0, 0, 0]),
    (23, 0, [23, 106, 0, 156, 68, 110, 52, 5]),
    (23, 3, [235, 86, 75, 54, 115, 132, 170, 94]),
    (23, 5, [238, 95, 158, 134, 56, 150, 13, 111]),
    (23, 33, [0, 0, 0, 0, 0, 0, 0, 0]),
    (24, 1, [46, 182, 0, 153, 30, 113, 113, 81]),
    (24, 2, [139, 153, 69, 88, 42, 108, 161, 19]),
    (24, 9, [8, 64, 87, 63, 101, 61, 88, 130]),
    (24, 34, [0, 0, 0, 0, 0, 0, 0, 0]),
    (25, 0, [228, 45, 0, 211, 128, 72, 197, 66]),
    (25, 5, [156, 21, 65, 94, 63, 136, 194, 95]),
    (25, 35, [0, 0, 0, 0, 0, 0, 0, 0]),
    (26, 2, [29, 67, 0, 90, 142, 36, 164, 146]),
    (26, 7, [143, 137, 100, 6, 28, 38, 172, 66]),
    (26, 12, [160, 55, 13, 221, 100, 53, 49, 190]),
    (26, 13, [122, 85, 7, 6, 133, 145, 161, 86]),
    (26, 36, [0, 0, 0, 0, 0, 0, 0, 0]),
    (27, 0, [8, 103, 0, 27, 13, 42, 168, 64]),
    (27, 6, [151, 50, 32, 118, 10, 104, 193, 181]),
    (27, 37, [0, 0, 0, 0, 0, 0, 0, 0]),
    (28, 1, [98, 70, 0, 216, 106, 64, 14, 7]),
    (28, 2, [101, 111, 126, 212, 77, 24, 186, 144]),
    (28, 5, [135, 168, 110, 193, 43, 149, 46, 16]),
    (28, 38, [0, 0, 0, 0, 0, 0, 0, 0]),
    (29, 0, [18, 110, 0, 108, 133, 139, 50, 25]),
    (29, 4, [28, 17, 154, 61, 25, 161, 27, 57]),
    (29, 39, [0, 0, 0, 0, 0, 0, 0, 0]),
    (30, 2, [71, 120, 0, 106, 87, 84, 70, 37]),
    (30, 5, [240, 154, 35, 44, 56, 173, 17, 139]),
    (30, 7, [9, 52, 51, 185, 104, 93, 50, 221]),
    (30, 9, [84, 56, 134, 176, 70, 29, 6, 17]),
    (30, 40, [0, 0, 0, 0, 0, 0, 0, 0]),
    (31, 1, [106, 3, 0, 147, 80, 117, 115, 201]),
    (31, 13, [1, 170, 20, 182, 139, 148, 189, 46]),
    (31, 41, [0, 0, 0, 0, 0, 0, 0, 0]),
    (32, 0, [242, 84, 0, 108, 32, 116, 110, 179]),
    (32, 5, [44, 8, 20, 21, 89, 73, 0, 14]),
    (32, 12, [166, 17, 122, 110, 71, 142, 163, 116]),
    (32, 42, [0, 0, 0, 0, 0, 0, 0, 0]),
    (33, 2, [132, 165, 0, 71, 135, 105, 163, 46]),
    (33, 7, [164, 179, 88, 12, 6, 137, 173, 2]),
    (33, 10, [235, 124, 13, 109, 2, 29, 179, 106]),
    (33, 43, [0, 0, 0, 0, 0, 0, 0, 0]),
    (34, 0, [147, 173, 0, 29, 37, 11, 197, 184]),
    (34, 12, [85, 177, 19, 201, 25, 41, 191, 135]),
    (34, 13, [36, 12, 78, 69, 114, 162, 193, 141]),
    (34, 44, [0, 0, 0, 0, 0, 0, 0, 0]),
    (35, 1, [57, 77, 0, 91, 60, 126, 157, 85]),
    (35, 5, [40, 184, 157, 165, 137, 152, 167, 225]),
    (35, 11, [63, 18, 6, 55, 93, 172, 181, 175]),
    (35, 45, [0, 0, 0, 0, 0, 0, 0, 0]),
    (36, 0, [140, 25, 0, 1, 121, 73, 197, 178]),
    (36, 2, [38, 151, 63, 175, 129, 154, 167, 112]),
    (36, 7, [154, 170, 82, 83, 26, 129, 179, 106]),
    (36, 46, [0, 0, 0, 0, 0, 0, 0, 0]),
    (37, 10, [219, 37, 0, 40, 97, 167, 181, 154]),
    (37, 13, [151, 31, 144, 12, 56, 38, 193, 114]),
    (37, 47, [0, 0, 0, 0, 0, 0, 0, 0]),
    (38, 1, [31, 84, 0, 37, 1, 112, 157, 42]),
    (38, 5, [66, 151, 93, 97, 70, 7, 173, 41]),
    (38, 11, [38, 190, 19, 46, 1, 19, 191, 105]),
    (38, 48, [0, 0, 0, 0, 0, 0, 0, 0]),
    (39, 0, [239, 93, 0, 106, 119, 109, 181, 167]),
    (39, 7, [172, 132, 24, 181, 32, 6, 157, 45]),
    (39, 12, [34, 57, 138, 154, 142, 105, 173, 189]),
    (39, 49, [0, 0, 0, 0, 0, 0, 0, 0]),
    (40, 2, [0, 103, 0, 98, 6, 160, 193, 78]),
    (40, 10, [75, 107, 36, 35, 73, 156, 163, 67]),
    (40, 13, [120, 163, 143, 36, 102, 82, 179, 180]),
    (40, 50, [0, 0, 0, 0, 0, 0, 0, 0]),
    (41, 1, [129, 147, 0, 120, 48, 132, 191, 53]),
    (41, 5, [229, 7, 2, 101, 47, 6, 197, 215]),
    (41, 11, [118, 60, 55, 81, 19, 8, 167, 230]),
    (41, 51, [0, 0, 0, 0, 0, 0, 0, 0]),
];

/// Return the set index `iLS` containing lifting size `z`, if supported.
fn lifting_set_index(z: usize) -> Option<usize> {
    LIFTING_SETS.iter().position(|set| set.contains(&z))
}

/// Return the lifted shift `P(i, j) = V(i, j) mod Z` for one base entry.
fn lifted_shift(entry: &(u8, u8, [u16; 8]), set: usize, lifting: usize) -> usize {
    usize::from(entry.2[set]) % lifting
}

/// Select the LDPC base graph for payload size `A` and code rate `R`.
///
/// Implements TS 38.212 v17.8.0 §§6.2.2 and 7.2.2: base graph 2 if
/// `A <= 292`, or if `A <= 3824` and `R <= 0.67`, or if `R <= 0.25`;
/// otherwise base graph 1. Returns `1` or `2`.
///
/// The rate is the exact fraction `code_rate_num / code_rate_den`,
/// compared in integer arithmetic against `67 / 100` and `1 / 4`. A zero
/// denominator satisfies neither rate condition, so only the
/// `A <= 292` condition can then select base graph 2.
#[allow(
    dead_code,
    reason = "BG1 selection for transport blocks above the current tier; exercised by unit tests"
)]
pub(crate) fn base_graph_for(a_bits: usize, code_rate_num: usize, code_rate_den: usize) -> u8 {
    let num = code_rate_num as u128;
    let den = code_rate_den as u128;
    let rate_le_0_67 = den > 0 && num * 100 <= 67 * den;
    let rate_le_0_25 = den > 0 && num * 4 <= den;
    if a_bits <= 292 || (a_bits <= 3824 && rate_le_0_67) || rate_le_0_25 {
        2
    } else {
        1
    }
}

/// Return whether every lifted parity check holds for `bits`.
///
/// `bits` is the full `52 * Z` lifted word in block-column order. Entry
/// `(i, j, V)` contributes bit `j * Z + (r + P(i, j)) mod Z` to check
/// `i * Z + r`, because §5.3.2 replaces it by the identity matrix
/// circularly shifted right by `P(i, j)`.
fn parity_satisfied(bits: &[u8], lifting: usize, set: usize) -> bool {
    if bits.len() != BG2_COLS * lifting {
        return false;
    }
    let mut syndrome = vec![0_u8; BG2_ROWS * lifting];
    for entry in &BG2_ENTRIES {
        let row_base = usize::from(entry.0) * lifting;
        let col_base = usize::from(entry.1) * lifting;
        let shift = lifted_shift(entry, set, lifting);
        for r in 0..lifting {
            syndrome[row_base + r] ^= bits[col_base + (r + shift) % lifting] & 1;
        }
    }
    syndrome.iter().all(|&value| value == 0)
}

/// Return the hard decisions for a-posteriori LLRs favoring bit 0.
fn hard_bits(app: &[f64]) -> Vec<u8> {
    app.iter().map(|&value| u8::from(value < 0.0)).collect()
}

/// Return the min-sum offset: a fixed fraction of the median non-zero
/// channel magnitude, or zero when every channel magnitude is zero.
///
/// The input LLR scaling is unspecified, so a fixed absolute offset
/// would be meaningless for very small or very large magnitudes.
fn min_sum_offset(channel: &[f64]) -> f64 {
    let mut magnitudes: Vec<f64> = channel
        .iter()
        .map(|value| value.abs())
        .filter(|value| *value > 0.0)
        .collect();
    if magnitudes.is_empty() {
        return 0.0;
    }
    magnitudes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    OFFSET_FRACTION * magnitudes[magnitudes.len() / 2]
}

/// Decode one base-graph-2 code block from its mother-codeword LLRs.
///
/// `mother_llrs` holds the `N = 50 * lifting` transmitted codeword bits
/// of TS 38.212 §5.3.2 in encoded order `d`: the `8 * lifting`
/// unpunctured systematic bits `c[2 * Z..10 * Z]` followed by the
/// `42 * lifting` parity bits. Positive LLRs favor bit 0 and an LLR of
/// `0.0` contributes no evidence. Rate matching must already be undone:
/// repetitions combined and untransmitted positions filled with `0.0`.
/// The `2 * lifting` systematic bits punctured by §5.3.2 step 2 are not
/// part of the input; they are seeded with `0.0` internally and
/// recovered by the decoder.
///
/// On success, returns the `10 * lifting` systematic bits
/// `c[0..10 * Z]`, one bit (`0` or `1`) per byte, including the
/// punctured prefix and any filler positions the caller inserted.
/// Decoding is layered offset-min-sum belief propagation over block
/// rows, stopping as soon as every parity check passes; one iteration
/// is one pass over all 42 block rows.
///
/// Returns `None` if `lifting` is not in Table 5.3.2-1, if the input
/// length is not `50 * lifting`, if any LLR is non-finite, or if no
/// word satisfying every parity check is found within `iterations`
/// passes. With `iterations == 0`, only the channel hard decisions are
/// tested against the parity checks.
pub(crate) fn decode_bg2(
    mother_llrs: &[f32],
    lifting: usize,
    iterations: usize,
) -> Option<Vec<u8>> {
    let set = lifting_set_index(lifting)?;
    if mother_llrs.len() != MOTHER_COLS * lifting {
        return None;
    }
    if mother_llrs.iter().any(|llr| !llr.is_finite()) {
        return None;
    }

    // Widen to f64 so combining finite f32 evidence cannot overflow, and
    // prepend the punctured systematic columns as erasures.
    let mut app = vec![0.0_f64; BG2_COLS * lifting];
    for (slot, &llr) in app[PUNCTURED_COLS * lifting..].iter_mut().zip(mother_llrs) {
        *slot = f64::from(llr);
    }
    let offset = min_sum_offset(&app);

    // Base entries grouped by block row, with lifted shifts resolved.
    let mut row_entries: Vec<Vec<(usize, usize)>> = vec![Vec::new(); BG2_ROWS];
    for (index, entry) in BG2_ENTRIES.iter().enumerate() {
        row_entries[usize::from(entry.0)].push((index, lifted_shift(entry, set, lifting)));
    }
    // Check-to-variable messages, one per lifted edge of each base entry.
    let mut messages = vec![0.0_f64; BG2_ENTRIES.len() * lifting];

    let systematic = |app: &[f64]| -> Option<Vec<u8>> {
        let bits = hard_bits(app);
        if parity_satisfied(&bits, lifting, set) {
            Some(bits[..SYSTEMATIC_COLS * lifting].to_vec())
        } else {
            None
        }
    };
    if let Some(bits) = systematic(&app) {
        return Some(bits);
    }

    let mut extrinsic: Vec<f64> = Vec::new();
    let mut updated: Vec<f64> = Vec::new();
    for _ in 0..iterations {
        for entries in &row_entries {
            let degree = entries.len();
            if degree < 2 {
                continue;
            }
            extrinsic.resize(degree, 0.0);
            updated.resize(degree, 0.0);
            for r in 0..lifting {
                let mut min1 = f64::INFINITY;
                let mut min2 = f64::INFINITY;
                let mut argmin = 0_usize;
                let mut sign = 1.0_f64;
                for (slot, &(index, shift)) in entries.iter().enumerate() {
                    let variable =
                        usize::from(BG2_ENTRIES[index].1) * lifting + (r + shift) % lifting;
                    let value = app[variable] - messages[index * lifting + r];
                    extrinsic[slot] = value;
                    if value < 0.0 {
                        sign = -sign;
                    }
                    let magnitude = value.abs();
                    if magnitude < min1 {
                        min2 = min1;
                        min1 = magnitude;
                        argmin = slot;
                    } else if magnitude < min2 {
                        min2 = magnitude;
                    }
                }
                for (slot, &(index, shift)) in entries.iter().enumerate() {
                    let variable =
                        usize::from(BG2_ENTRIES[index].1) * lifting + (r + shift) % lifting;
                    let smallest = if slot == argmin { min2 } else { min1 };
                    let magnitude = (smallest - offset).max(0.0);
                    let own_sign = if extrinsic[slot] < 0.0 { -1.0 } else { 1.0 };
                    updated[slot] = sign * own_sign * magnitude;
                    let edge = index * lifting + r;
                    app[variable] += updated[slot] - messages[edge];
                }
                for (slot, &(index, _)) in entries.iter().enumerate() {
                    messages[index * lifting + r] = updated[slot];
                }
            }
        }
        if let Some(bits) = systematic(&app) {
            return Some(bits);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        BG2_COLS, BG2_ENTRIES, BG2_ROWS, LIFTING_SETS, MOTHER_COLS, PUNCTURED_COLS,
        SYSTEMATIC_COLS, base_graph_for, decode_bg2, lifted_shift, lifting_set_index,
        parity_satisfied,
    };

    /// Deterministic xorshift64* stream for reproducible fixtures.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut value = self.0;
            value ^= value >> 12;
            value ^= value << 25;
            value ^= value >> 27;
            self.0 = value;
            value.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn bit(&mut self) -> u8 {
            u8::try_from(self.next_u64() & 1).unwrap_or(0)
        }
    }

    fn shift_of(row: u8, col: u8, set: usize, lifting: usize) -> usize {
        let entry = BG2_ENTRIES
            .iter()
            .find(|entry| entry.0 == row && entry.1 == col)
            .expect("base entry must exist");
        lifted_shift(entry, set, lifting)
    }

    /// XOR `src`, circularly shifted as operators in §5.3.2 do, into `dst`:
    /// `dst[r] ^= src[(r + shift) mod Z]`. Both blocks hold `Z` bits.
    fn xor_shifted(dst: &mut [u8], src: &[u8], shift: usize) {
        let lifting = dst.len();
        for (r, slot) in dst.iter_mut().enumerate() {
            *slot ^= src[(r + shift) % lifting];
        }
    }

    /// Encode systematic bits into the full `52 * Z` lifted codeword.
    ///
    /// The parity part of base graph 2 is a double-diagonal core in block
    /// rows and columns `0..4` / `10..14` plus one identity entry
    /// `(i, i + 10)` per remaining row. Summing the four core row
    /// equations cancels the last three core parity blocks and leaves
    /// `S(b) * p0 = t0 ^ t1 ^ t2 ^ t3`, where `S(b)` is the circulant
    /// shift of entry `(2, 10)`; the other blocks follow by substitution.
    fn encode_bg2(systematic: &[u8], lifting: usize) -> Vec<u8> {
        let set = lifting_set_index(lifting).expect("supported lifting");
        assert_eq!(systematic.len(), SYSTEMATIC_COLS * lifting);
        assert!(systematic.iter().all(|&bit| bit <= 1));

        // Systematic contribution t(i) to every block row.
        let mut partial = vec![0_u8; BG2_ROWS * lifting];
        for entry in BG2_ENTRIES.iter().filter(|entry| entry.1 < 10) {
            let row = usize::from(entry.0);
            let col = usize::from(entry.1);
            let shift = lifted_shift(entry, set, lifting);
            let (dst, src) = (
                &mut partial[row * lifting..(row + 1) * lifting],
                &systematic[col * lifting..(col + 1) * lifting],
            );
            xor_shifted(dst, src, shift);
        }

        // The closed form below relies on this exact core pattern.
        let core: Vec<(u8, u8)> = BG2_ENTRIES
            .iter()
            .filter(|entry| entry.0 < 4 && entry.1 >= 10)
            .map(|entry| (entry.0, entry.1))
            .collect();
        assert_eq!(
            core,
            [
                (0, 10),
                (0, 11),
                (1, 11),
                (1, 12),
                (2, 10),
                (2, 12),
                (2, 13),
                (3, 10),
                (3, 13)
            ]
        );
        let shift_a = shift_of(0, 10, set, lifting);
        let shift_b = shift_of(2, 10, set, lifting);
        assert_eq!(shift_of(3, 10, set, lifting), shift_a);
        for (row, col) in [(0, 11), (1, 11), (1, 12), (2, 12), (2, 13), (3, 13)] {
            assert_eq!(shift_of(row, col, set, lifting), 0);
        }

        let block = |word: &[u8], index: usize| -> Vec<u8> {
            word[index * lifting..(index + 1) * lifting].to_vec()
        };
        let mut sum = vec![0_u8; lifting];
        for row in 0..4 {
            xor_shifted(&mut sum, &block(&partial, row), 0);
        }
        let mut parity0 = vec![0_u8; lifting];
        xor_shifted(&mut parity0, &sum, (lifting - shift_b) % lifting);
        let shifted_parity0 = {
            let mut value = vec![0_u8; lifting];
            xor_shifted(&mut value, &parity0, shift_a);
            value
        };
        let mut parity1 = block(&partial, 0);
        xor_shifted(&mut parity1, &shifted_parity0, 0);
        let mut parity2 = block(&partial, 1);
        xor_shifted(&mut parity2, &parity1, 0);
        let mut parity3 = block(&partial, 3);
        xor_shifted(&mut parity3, &shifted_parity0, 0);
        let core_parity = [parity0, parity1, parity2, parity3];

        let mut codeword = vec![0_u8; BG2_COLS * lifting];
        codeword[..systematic.len()].copy_from_slice(systematic);
        for (offset, parity) in core_parity.iter().enumerate() {
            let col = SYSTEMATIC_COLS + offset;
            codeword[col * lifting..(col + 1) * lifting].copy_from_slice(parity);
        }
        for row in 4..BG2_ROWS {
            let mut parity = block(&partial, row);
            for entry in BG2_ENTRIES
                .iter()
                .filter(|entry| usize::from(entry.0) == row && entry.1 >= 10)
            {
                let col = usize::from(entry.1);
                if col == row + SYSTEMATIC_COLS {
                    assert_eq!(lifted_shift(entry, set, lifting), 0);
                } else {
                    assert!(col < SYSTEMATIC_COLS + 4);
                    let shift = lifted_shift(entry, set, lifting);
                    xor_shifted(&mut parity, &core_parity[col - SYSTEMATIC_COLS], shift);
                }
            }
            let col = row + SYSTEMATIC_COLS;
            codeword[col * lifting..(col + 1) * lifting].copy_from_slice(&parity);
        }
        assert!(parity_satisfied(&codeword, lifting, set));
        codeword
    }

    fn mother_llrs(codeword: &[u8], lifting: usize, magnitude: f32) -> Vec<f32> {
        codeword[PUNCTURED_COLS * lifting..]
            .iter()
            .map(|&bit| if bit == 0 { magnitude } else { -magnitude })
            .collect()
    }

    fn random_systematic(lifting: usize, seed: u64) -> Vec<u8> {
        let mut rng = Rng(seed);
        (0..SYSTEMATIC_COLS * lifting).map(|_| rng.bit()).collect()
    }

    #[test]
    fn table_has_expected_shape_and_counts() {
        assert_eq!(BG2_ENTRIES.len(), 197);
        let mut previous = None;
        let mut row_weights = [0_usize; BG2_ROWS];
        let mut col_seen = [false; BG2_COLS];
        for entry in &BG2_ENTRIES {
            let key = (entry.0, entry.1);
            assert!(previous.is_none_or(|prev| prev < key), "entries sorted");
            previous = Some(key);
            assert!(usize::from(entry.0) < BG2_ROWS);
            assert!(usize::from(entry.1) < BG2_COLS);
            row_weights[usize::from(entry.0)] += 1;
            col_seen[usize::from(entry.1)] = true;
        }
        assert_eq!(
            row_weights,
            [
                8, 10, 8, 10, 4, 6, 6, 6, 4, 5, 5, 5, 4, 5, 5, 4, 5, 5, 4, 4, 4, 4, 3, 4, 4, 3, 5,
                3, 4, 3, 5, 3, 4, 4, 4, 4, 4, 3, 4, 4, 4, 4,
            ]
        );
        assert!(col_seen.iter().all(|&seen| seen), "every column used");
        // Extension rows carry one identity entry at column i + 10.
        for row in 4..BG2_ROWS {
            let col = u8::try_from(row + SYSTEMATIC_COLS).unwrap_or(0);
            let entry = BG2_ENTRIES
                .iter()
                .find(|entry| usize::from(entry.0) == row && entry.1 == col)
                .expect("extension identity must exist");
            assert_eq!(entry.2, [0; 8]);
        }
        // Table 5.3.2-1 holds 51 distinct lifting sizes in eight sets.
        let total: usize = LIFTING_SETS.iter().map(|set| set.len()).sum();
        assert_eq!(total, 51);
        for (z, set) in [
            (2, 0),
            (256, 0),
            (384, 1),
            (320, 2),
            (224, 3),
            (288, 4),
            (352, 5),
            (208, 6),
            (240, 7),
        ] {
            assert_eq!(lifting_set_index(z), Some(set));
        }
        for z in [0, 1, 17, 100, 385] {
            assert_eq!(lifting_set_index(z), None);
        }
    }

    #[test]
    fn base_graph_selection_boundaries() {
        for (a_bits, num, den, expected) in [
            (0, 1, 1, 2),
            (292, 9, 10, 2),
            (293, 9, 10, 1),
            (3824, 67, 100, 2),
            (3824, 2, 3, 2),
            (3824, 68, 100, 1),
            (3825, 67, 100, 1),
            (3825, 1, 4, 2),
            (10_000, 25, 100, 2),
            (10_000, 26, 100, 1),
            (292, 1, 0, 2),
            (293, 0, 0, 1),
            (usize::MAX, usize::MAX, usize::MAX, 1),
        ] {
            assert_eq!(
                base_graph_for(a_bits, num, den),
                expected,
                "{a_bits} {num}/{den}"
            );
        }
    }

    #[test]
    fn zero_codeword_decodes_to_zeros() {
        for lifting in [16, 128] {
            let llrs = vec![5.0_f32; MOTHER_COLS * lifting];
            assert_eq!(
                decode_bg2(&llrs, lifting, 50),
                Some(vec![0_u8; SYSTEMATIC_COLS * lifting])
            );
        }
        // Fully erased input has the zero word as its hard decision, and
        // the zero word satisfies every check; callers gate on CRC.
        let erased = vec![0.0_f32; MOTHER_COLS * 16];
        assert_eq!(
            decode_bg2(&erased, 16, 50),
            Some(vec![0_u8; SYSTEMATIC_COLS * 16])
        );
    }

    #[test]
    fn encoder_satisfies_parity_across_lifting_sets() {
        for lifting in [2, 3, 5, 7, 9, 11, 13, 15, 16, 128, 384] {
            let systematic = random_systematic(lifting, 0x5eed + lifting as u64);
            let codeword = encode_bg2(&systematic, lifting);
            assert_eq!(&codeword[..systematic.len()], systematic.as_slice());
            let set = lifting_set_index(lifting).expect("supported lifting");
            assert!(parity_satisfied(&codeword, lifting, set));
        }
    }

    #[test]
    fn decodes_perfect_codewords() {
        for (lifting, magnitude) in [(16, 4.0), (128, 4.0), (24, 1.0)] {
            let systematic = random_systematic(lifting, 0xc0de + lifting as u64);
            // The fixture must exercise recovery of the punctured prefix.
            assert!(systematic[..PUNCTURED_COLS * lifting].contains(&1));
            let codeword = encode_bg2(&systematic, lifting);
            let llrs = mother_llrs(&codeword, lifting, magnitude);
            assert_eq!(decode_bg2(&llrs, lifting, 50), Some(systematic));
        }
    }

    #[test]
    fn decodes_mildly_noised_codewords() {
        for lifting in [16, 128] {
            let systematic = random_systematic(lifting, 0xbeef + lifting as u64);
            let codeword = encode_bg2(&systematic, lifting);
            let mut llrs = mother_llrs(&codeword, lifting, 4.0);
            let mut rng = Rng(0x4015e + lifting as u64);
            for llr in &mut llrs {
                let sample = u16::try_from(rng.next_u64() % 2000).unwrap_or(0);
                let noise = f32::from(sample) / 500.0 - 2.0;
                *llr += noise;
            }
            // A sparse set of outright sign flips on top of the noise.
            for index in (0..llrs.len()).step_by(97) {
                llrs[index] = -llrs[index].signum() * 2.0;
            }
            assert_eq!(decode_bg2(&llrs, lifting, 50), Some(systematic));
        }
    }

    #[test]
    fn corrects_single_flip_and_zero_iterations_only_checks() {
        let lifting = 16;
        let systematic = random_systematic(lifting, 0xf110);
        let codeword = encode_bg2(&systematic, lifting);
        let mut llrs = mother_llrs(&codeword, lifting, 4.0);
        llrs[0] = -llrs[0];
        assert_eq!(decode_bg2(&llrs, lifting, 0), None);
        assert_eq!(decode_bg2(&llrs, lifting, 50), Some(systematic));
    }

    #[test]
    fn rejects_invalid_inputs() {
        let lifting = 16;
        let good = vec![5.0_f32; MOTHER_COLS * lifting];
        assert_eq!(decode_bg2(&good[..good.len() - 1], lifting, 10), None);
        assert_eq!(decode_bg2(&[], lifting, 10), None);
        assert_eq!(decode_bg2(&vec![5.0; MOTHER_COLS * 17], 17, 10), None);
        assert_eq!(decode_bg2(&vec![5.0; MOTHER_COLS * 100], 100, 10), None);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut llrs = good.clone();
            llrs[3] = bad;
            assert_eq!(decode_bg2(&llrs, lifting, 10), None);
        }
    }

    #[test]
    fn random_and_single_flip_words_fail_parity() {
        let lifting = 16;
        let set = lifting_set_index(lifting).expect("supported lifting");
        let mut rng = Rng(0x1234_5678);
        let random: Vec<u8> = (0..BG2_COLS * lifting).map(|_| rng.bit()).collect();
        assert!(!parity_satisfied(&random, lifting, set));

        let systematic = random_systematic(lifting, 0xabcd);
        let mut codeword = encode_bg2(&systematic, lifting);
        assert!(parity_satisfied(&codeword, lifting, set));
        codeword[0] ^= 1;
        assert!(!parity_satisfied(&codeword, lifting, set));
        assert!(!parity_satisfied(
            &codeword[..codeword.len() - 1],
            lifting,
            set
        ));
    }
}
