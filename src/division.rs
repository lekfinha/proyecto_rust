//! Big-integer division via Newton-Raphson reciprocal iteration.
//!
//! Instead of Knuth's O(n*d) schoolbook long division, this computes an
//! approximate reciprocal of the divisor (doubling precision each step, so
//! total cost is dominated by the final, largest multiplication) and then
//! runs a bounded self-correcting fixup loop. The fixup loop means the
//! Newton precision/guard bookkeeping only has to be "close enough": any
//! remaining error is absorbed by a handful of extra add/sub-and-compare
//! steps, so correctness never depends on getting the guard-limb count
//! exactly right.
use crate::bignat::BigNat;
use std::cmp::Ordering;

const GUARD_LIMBS: usize = 2;

pub fn div_rem(n: &BigNat, d: &BigNat) -> (BigNat, BigNat) {
    assert!(!d.is_zero(), "division by zero");
    if n.cmp_mag(d) == Ordering::Less {
        return (BigNat::zero(), n.clone());
    }

    let dn = d.limbs.len();
    let nn = n.limbs.len();
    let target_m = nn.saturating_sub(dn) + GUARD_LIMBS + 1;

    let reciprocal = newton_reciprocal(d, target_m);
    let product = n * &reciprocal;
    let mut q = product.shift_limbs_right(dn + target_m);

    // Self-correcting fixup: Newton's error is at most a few ULPs given the
    // guard limbs above, so this loop runs a small, bounded number of times.
    loop {
        let candidate_product = &q * d;
        match n.checked_sub(&candidate_product) {
            Some(r) => {
                if r.cmp_mag(d) == Ordering::Less {
                    return (q, r);
                }
                q += &BigNat::one();
            }
            None => {
                q = q
                    .checked_sub(&BigNat::one())
                    .expect("Newton division quotient underflowed below zero");
            }
        }
    }
}

/// Approximates floor(B^(dn + m) / d), where dn = d.limbs.len() and
/// B = 2^32. Precision doubles each iteration starting from a direct
/// hardware-division seed on d's top two limbs.
fn newton_reciprocal(d: &BigNat, target_m: usize) -> BigNat {
    let dn = d.limbs.len();
    let top = top_limbs_as_u64(d, 2);
    let seed: u128 = (1u128 << 96) / top as u128;
    let mut seed_limbs = vec![seed as u32, (seed >> 32) as u32, (seed >> 64) as u32];
    while seed_limbs.last() == Some(&0) {
        seed_limbs.pop();
    }
    let mut x = BigNat { limbs: seed_limbs };
    let mut m = 1usize;

    while m < target_m {
        let m_new = (2 * m).min(target_m);
        let shift = dn + m_new;
        let x_scaled = x.shift_limbs_left(m_new - m);
        let t = d * &x_scaled;
        let two_b_shift = two_at(shift);
        let e = two_b_shift.checked_sub(&t).unwrap_or_else(BigNat::zero);
        x = (&x_scaled * &e).shift_limbs_right(shift);
        m = m_new;
    }
    x
}

/// The value 2 * B^shift, i.e. a single limb `2` at position `shift`.
fn two_at(shift: usize) -> BigNat {
    let mut limbs = vec![0u32; shift];
    limbs.push(2);
    BigNat { limbs }
}

/// Packs the top `count` limbs of `d` into a u64 (most significant first).
/// `count` must be <= 2.
fn top_limbs_as_u64(d: &BigNat, count: usize) -> u64 {
    let n = d.limbs.len();
    let mut value: u64 = 0;
    for offset in 0..count {
        let limb = if offset < n { d.limbs[n - 1 - offset] } else { 0 };
        value |= (limb as u64) << (32 * (count - 1 - offset));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_bigint::BigUint;

    fn to_biguint(n: &BigNat) -> BigUint {
        let mut result = BigUint::default();
        for &limb in n.limbs.iter().rev() {
            result <<= 32u32;
            result += limb;
        }
        result
    }

    #[test]
    fn matches_reference_division_on_random_sizes() {
        use rand::Rng;
        let mut rng = rand::rng();
        for _ in 0..50 {
            let n_limbs: usize = rng.random_range(1..80);
            let d_limbs: usize = rng.random_range(1..n_limbs + 1);
            let n = BigNat::from_limbs((0..n_limbs).map(|_| rng.random()).collect());
            let mut d = BigNat::from_limbs((0..d_limbs).map(|_| rng.random::<u32>()).collect());
            if d.is_zero() {
                d = BigNat::one();
            }
            let (q, r) = div_rem(&n, &d);
            let expected_q = to_biguint(&n) / to_biguint(&d);
            let expected_r = to_biguint(&n) % to_biguint(&d);
            assert_eq!(to_biguint(&q), expected_q);
            assert_eq!(to_biguint(&r), expected_r);
        }
    }

    #[test]
    fn divides_large_pow10_by_small_divisor() {
        let n = BigNat::pow10(200);
        let d = BigNat { limbs: vec![999_999_937] };
        let (q, r) = div_rem(&n, &d);
        let mut back = &q * &d;
        back += &r;
        assert_eq!(back, n);
    }
}
