//! Optional GMP-backed engine (`--features gmp`), used only as a speed
//! baseline: GMP's `mpz` already ships production-grade Toom-Cook/FFT
//! multiplication and Burnikel-Ziegler division in C/asm, so this is a
//! deliberately thin wrapper rather than a second home-grown implementation.
use rayon::join;
use rug::Integer;

const LEAF_TERMS: u32 = 32;
const PARALLEL_CUTOFF: u32 = 256;

fn binary_split(a: u32, b: u32) -> (Integer, Integer) {
    if b - a <= LEAF_TERMS {
        let mut p = Integer::new();
        let mut q = Integer::from(1);
        for k in (a + 1)..=b {
            p *= k;
            p += 1;
            q *= k;
        }
        return (p, q);
    }

    let middle = (a + b) / 2;
    let ((left_p, left_q), (right_p, right_q)) = if b - a >= PARALLEL_CUTOFF {
        join(|| binary_split(a, middle), || binary_split(middle, b))
    } else {
        (binary_split(a, middle), binary_split(middle, b))
    };

    let p = Integer::from(&left_p * &right_q) + &right_p;
    let q = left_q * right_q;
    (p, q)
}

fn terms_needed(digits: usize) -> u32 {
    let target = digits as f64 * std::f64::consts::LN_10;
    let mut factorial_log = 0.0;
    let mut n = 1u32;
    while factorial_log < target {
        n += 1;
        factorial_log += (n as f64).ln();
    }
    n
}

pub fn compute_e(digits: usize) -> String {
    let n = terms_needed(digits + 16);
    let (p, q) = binary_split(0, n);
    let scale = Integer::from(Integer::u_pow_u(10, digits as u32));
    let numerator = Integer::from(&p + &q) * scale;
    let quotient = numerator / &q;
    let mut text = quotient.to_string();
    if text.len() <= digits {
        text = "0".repeat(digits + 1 - text.len()) + &text;
    }
    let split_at = text.len() - digits;
    format!("{}.{}", &text[..split_at], &text[split_at..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_digits_of_e() {
        assert_eq!(compute_e(20), "2.71828182845904523536");
    }
}
