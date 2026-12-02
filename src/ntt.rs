//! Exact-integer big multiplication via Number Theoretic Transform (NTT).
//!
//! Replaces the old `f64` FFT path: three 63-bit NTT-friendly primes are
//! transformed independently and the results are recombined with Garner's
//! CRT algorithm, so there is no floating-point rounding anywhere in the
//! pipeline. Each prime p_i satisfies p_i = k_i * 2^32 + 1 (verified prime,
//! with a confirmed primitive 2^32-th root of unity), which supports
//! transform lengths far beyond anything a 1e9-digit multiplication needs.
use rayon::join;

const PRIMES: [u64; 3] = [
    4_611_686_160_161_308_673,
    4_611_686_417_859_346_433,
    4_611_686_443_629_150_209,
];
// Each ROOTS[i] has multiplicative order exactly 2^32 modulo PRIMES[i].
const ROOTS: [u64; 3] = [
    3_832_232_666_180_422_922,
    275_302_592_461_354_091,
    2_002_949_177_250_031_821,
];
const ROOT_ORDER_LOG2: u32 = 32;

fn mulmod(a: u64, b: u64, m: u64) -> u64 {
    // ponytail: plain u128 widening mulmod (a software 128-bit remainder per
    // butterfly). Upgrade to Barrett/Montgomery reduction per prime if
    // profiling shows the NTT inner loop is modmul-bound at the 1e9-digit scale.
    ((a as u128 * b as u128) % m as u128) as u64
}

fn modpow(mut base: u64, mut exp: u64, m: u64) -> u64 {
    base %= m;
    let mut result = 1u64 % m;
    while exp > 0 {
        if exp & 1 == 1 {
            result = mulmod(result, base, m);
        }
        base = mulmod(base, base, m);
        exp >>= 1;
    }
    result
}

fn modinv(a: u64, m: u64) -> u64 {
    modpow(a, m - 2, m)
}

fn bit_reverse_permute(data: &mut [u64]) {
    let n = data.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            data.swap(i, j);
        }
    }
}

fn ntt_inplace(data: &mut [u64], invert: bool, prime_idx: usize) {
    let n = data.len();
    let m = PRIMES[prime_idx];
    bit_reverse_permute(data);

    let mut len = 2usize;
    while len <= n {
        let s = len.trailing_zeros();
        let base_root = modpow(ROOTS[prime_idx], 1u64 << (ROOT_ORDER_LOG2 - s), m);
        let w = if invert { modinv(base_root, m) } else { base_root };
        let half = len / 2;
        for block in data.chunks_exact_mut(len) {
            let mut wn = 1u64;
            for j in 0..half {
                let u = block[j];
                let v = mulmod(block[j + half], wn, m);
                block[j] = { let s = u + v; if s >= m { s - m } else { s } };
                block[j + half] = { let s = u + m - v; if s >= m { s - m } else { s } };
                wn = mulmod(wn, w, m);
            }
        }
        len <<= 1;
    }

    if invert {
        let inv_n = modinv(n as u64 % m, m);
        for x in data.iter_mut() {
            *x = mulmod(*x, inv_n, m);
        }
    }
}

fn convolve_mod_prime(a: &[u32], b: &[u32], n: usize, prime_idx: usize) -> Vec<u64> {
    let m = PRIMES[prime_idx];
    let mut fa: Vec<u64> = Vec::with_capacity(n);
    fa.extend(a.iter().map(|&x| x as u64 % m));
    fa.resize(n, 0);
    let mut fb: Vec<u64> = Vec::with_capacity(n);
    fb.extend(b.iter().map(|&x| x as u64 % m));
    fb.resize(n, 0);

    ntt_inplace(&mut fa, false, prime_idx);
    ntt_inplace(&mut fb, false, prime_idx);
    for (x, y) in fa.iter_mut().zip(fb.iter()) {
        *x = mulmod(*x, *y, m);
    }
    ntt_inplace(&mut fa, true, prime_idx);
    fa
}

/// Combines three residues (mod PRIMES[0..3]) into the exact coefficient
/// value via Garner's algorithm. For inputs within this project's supported
/// range (<= ~1.07e9 digits, i.e. convolution coefficients < 2^92), the
/// first two primes already span more range than the coefficient can reach
/// (p0*p1 has ~126 bits), so the third residue's Garner term is always
/// exactly zero; it is kept as a live correctness checksum rather than
/// dropped, per the three-prime CRT design.
fn garner_combine(r0: u64, r1: u64, r2: u64) -> u128 {
    let p0 = PRIMES[0];
    let p1 = PRIMES[1];
    let p2 = PRIMES[2];

    let t0 = r0;

    let p0_mod_p1 = p0 % p1;
    let inv_p0_p1 = modinv(p0_mod_p1, p1);
    let diff1 = ((r1 as i128 - t0 as i128).rem_euclid(p1 as i128)) as u64;
    let t1 = mulmod(diff1, inv_p0_p1, p1);

    let p0_mod_p2 = p0 % p2;
    let p1_mod_p2 = p1 % p2;
    let p0p1_mod_p2 = mulmod(p0_mod_p2, p1_mod_p2, p2);
    let inv_p0p1_p2 = modinv(p0p1_mod_p2, p2);
    let t0_mod_p2 = t0 % p2;
    let t1_p0_mod_p2 = mulmod(t1, p0_mod_p2, p2);
    let diff2 =
        ((r2 as i128 - t0_mod_p2 as i128 - t1_p0_mod_p2 as i128).rem_euclid(p2 as i128)) as u64;
    let t2 = mulmod(diff2, inv_p0p1_p2, p2);
    debug_assert_eq!(
        t2, 0,
        "coefficient exceeded the two-prime headroom (~2^126); input larger than the designed ~1e9-digit limit"
    );

    t0 as u128 + (t1 as u128) * (p0 as u128) + (t2 as u128) * (p0 as u128) * (p1 as u128)
}

/// Exact convolution of two limb sequences (base 2^32 digits), returned as
/// un-carried coefficients (index i holds the value of x^i's coefficient).
pub fn convolution(a: &[u32], b: &[u32]) -> Vec<u128> {
    let result_len = a.len() + b.len();
    let n = result_len.next_power_of_two().max(2);

    let (r0, (r1, r2)) = join(
        || convolve_mod_prime(a, b, n, 0),
        || {
            join(
                || convolve_mod_prime(a, b, n, 1),
                || convolve_mod_prime(a, b, n, 2),
            )
        },
    );

    let needed = result_len.saturating_sub(1).max(1).min(n);
    (0..needed)
        .map(|i| garner_combine(r0[i], r1[i], r2[i]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_convolution(a: &[u32], b: &[u32]) -> Vec<u128> {
        let mut result = vec![0u128; a.len() + b.len()];
        for (i, &x) in a.iter().enumerate() {
            for (j, &y) in b.iter().enumerate() {
                result[i + j] += x as u128 * y as u128;
            }
        }
        result
    }

    #[test]
    fn matches_naive_convolution_on_random_inputs() {
        use rand::Rng;
        let mut rng = rand::rng();
        for _ in 0..20 {
            let na = rng.random_range(1..300);
            let nb = rng.random_range(1..300);
            let a: Vec<u32> = (0..na).map(|_| rng.random()).collect();
            let b: Vec<u32> = (0..nb).map(|_| rng.random()).collect();
            let expected = naive_convolution(&a, &b);
            let actual = convolution(&a, &b);
            for i in 0..expected.len() {
                let got = actual.get(i).copied().unwrap_or(0);
                assert_eq!(got, expected[i], "mismatch at index {i}");
            }
        }
    }
}
