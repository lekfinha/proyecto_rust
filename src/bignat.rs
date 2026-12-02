//! Arbitrary-precision unsigned integer: little-endian base-2^32 limbs.
use crate::division;
use crate::ntt;
use std::cmp::Ordering;
use std::ops::{AddAssign, Mul};

pub const LIMB_BITS: u32 = 32;
/// Below this many limbs, schoolbook multiplication (O(n*m), tight inner
/// loop, no transform setup) beats NTT. Not deeply auto-tuned; re-measure if
/// the target hardware or limb size changes.
pub const SCHOOLBOOK_LIMIT: usize = 64;
/// Below this many limbs, base-10 conversion bottoms out into cheap
/// repeated division by 1e9 instead of a recursive split.
const DECIMAL_LEAF_LIMBS: usize = 48;

#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct BigNat {
    pub limbs: Vec<u32>,
}

impl BigNat {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn one() -> Self {
        Self { limbs: vec![1] }
    }

    pub fn from_u64(value: u64) -> Self {
        let mut limbs = Vec::new();
        let mut v = value;
        while v != 0 {
            limbs.push(v as u32);
            v >>= 32;
        }
        Self { limbs }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    /// Builds a value from raw limbs, trimming any trailing (most
    /// significant) zero limbs so the invariant "top limb is nonzero" holds.
    pub fn from_limbs(limbs: Vec<u32>) -> Self {
        let mut result = Self { limbs };
        result.normalize();
        result
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn cmp_mag(&self, other: &Self) -> Ordering {
        if self.limbs.len() != other.limbs.len() {
            return self.limbs.len().cmp(&other.limbs.len());
        }
        for i in (0..self.limbs.len()).rev() {
            match self.limbs[i].cmp(&other.limbs[i]) {
                Ordering::Equal => continue,
                other_order => return other_order,
            }
        }
        Ordering::Equal
    }

    pub fn bit_length(&self) -> u64 {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() as u64 - 1) * LIMB_BITS as u64
                + (LIMB_BITS - top.leading_zeros()) as u64,
        }
    }

    /// value * 2^(32 * k), implemented as prepending k zero limbs.
    pub fn shift_limbs_left(&self, k: usize) -> Self {
        if self.is_zero() || k == 0 {
            return self.clone();
        }
        let mut limbs = vec![0u32; k];
        limbs.extend_from_slice(&self.limbs);
        Self { limbs }
    }

    /// floor(value / 2^(32 * k)), implemented as dropping the k lowest limbs.
    pub fn shift_limbs_right(&self, k: usize) -> Self {
        if k >= self.limbs.len() {
            return Self::zero();
        }
        Self { limbs: self.limbs[k..].to_vec() }
    }

    pub fn mul_small(&self, factor: u32) -> Self {
        if factor == 0 || self.is_zero() {
            return Self::zero();
        }
        let mut result = Vec::with_capacity(self.limbs.len() + 1);
        let mut carry = 0u64;
        for &limb in &self.limbs {
            let value = limb as u64 * factor as u64 + carry;
            result.push(value as u32);
            carry = value >> 32;
        }
        if carry != 0 {
            result.push(carry as u32);
        }
        Self { limbs: result }
    }

    /// Divides by a single-limb divisor, returning (quotient, remainder).
    pub fn div_small(&self, divisor: u32) -> (Self, u32) {
        assert!(divisor != 0, "division by zero");
        let mut quotient = vec![0u32; self.limbs.len()];
        let mut rem: u64 = 0;
        for i in (0..self.limbs.len()).rev() {
            let cur = ((rem as u128) << 32) | self.limbs[i] as u128;
            quotient[i] = (cur / divisor as u128) as u32;
            rem = (cur % divisor as u128) as u64;
        }
        let mut q = Self { limbs: quotient };
        q.normalize();
        (q, rem as u32)
    }

    /// Checked subtraction: `None` if `other > self`.
    pub fn checked_sub(&self, other: &Self) -> Option<Self> {
        if self.cmp_mag(other) == Ordering::Less {
            return None;
        }
        let mut limbs = vec![0u32; self.limbs.len()];
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as i64;
            let b = other.limbs.get(i).copied().unwrap_or(0) as i64;
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += 1 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            limbs[i] = diff as u32;
        }
        let mut result = Self { limbs };
        result.normalize();
        Some(result)
    }

    fn mul_impl(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        if self.limbs.len().min(other.limbs.len()) < SCHOOLBOOK_LIMIT {
            self.mul_schoolbook(other)
        } else {
            self.mul_ntt(other)
        }
    }

    fn mul_schoolbook(&self, other: &Self) -> Self {
        let mut coefficients = vec![0u128; self.limbs.len() + other.limbs.len()];
        for (i, &left) in self.limbs.iter().enumerate() {
            for (j, &right) in other.limbs.iter().enumerate() {
                coefficients[i + j] += left as u128 * right as u128;
            }
        }
        Self::from_coefficients(coefficients)
    }

    fn mul_ntt(&self, other: &Self) -> Self {
        let coefficients = ntt::convolution(&self.limbs, &other.limbs);
        Self::from_coefficients(coefficients)
    }

    fn from_coefficients(coefficients: Vec<u128>) -> Self {
        let mut limbs = Vec::with_capacity(coefficients.len() + 2);
        let mut carry = 0u128;
        for coefficient in coefficients {
            carry += coefficient;
            limbs.push(carry as u32);
            carry >>= 32;
        }
        while carry != 0 {
            limbs.push(carry as u32);
            carry >>= 32;
        }
        let mut result = Self { limbs };
        result.normalize();
        result
    }

    /// Fast exponentiation: 10^exponent as a BigNat.
    pub fn pow10(exponent: usize) -> Self {
        if exponent == 0 {
            return Self::one();
        }
        let mut result = Self::one();
        let mut base = Self { limbs: vec![10] };
        let mut exp = exponent;
        while exp > 0 {
            if exp & 1 == 1 {
                result = &result * &base;
            }
            exp >>= 1;
            if exp > 0 {
                base = &base * &base;
            }
        }
        result
    }

    /// floor(self / divisor), remainder discarded.
    pub fn div(&self, divisor: &Self) -> Self {
        division::div_rem(self, divisor).0
    }

    /// (quotient, remainder) = (floor(self / divisor), self % divisor).
    pub fn div_rem(&self, divisor: &Self) -> (Self, Self) {
        division::div_rem(self, divisor)
    }

    /// Converts to a decimal string via recursive divide-and-conquer: split
    /// the value into a high and low half at a base-10^k boundary, convert
    /// each half independently, and concatenate (zero-padding the low half
    /// to exactly k digits). This avoids the O(digits^2) cost of repeatedly
    /// dividing the whole number by a small base.
    pub fn to_decimal_string(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        Self::decimal_rec(self.clone())
    }

    fn decimal_rec(value: Self) -> String {
        if value.limbs.len() <= DECIMAL_LEAF_LIMBS {
            return Self::leaf_to_decimal(value);
        }
        // k ~= half of value's decimal digit count (bits * log10(2) / 2).
        let k = ((value.bit_length() as f64) * std::f64::consts::LOG10_2 / 2.0) as usize;
        let k = k.max(1);
        let divisor = Self::pow10(k);
        let (hi, lo) = division::div_rem(&value, &divisor);
        // hi and lo convert independently, so run them concurrently.
        let (hi_str, lo_str) = rayon::join(|| Self::decimal_rec(hi), || Self::decimal_rec(lo));
        if lo_str.len() >= k {
            format!("{hi_str}{lo_str}")
        } else {
            format!("{hi_str}{}{lo_str}", "0".repeat(k - lo_str.len()))
        }
    }

    fn leaf_to_decimal(mut value: Self) -> String {
        if value.is_zero() {
            return "0".to_string();
        }
        let mut groups = Vec::new();
        while !value.is_zero() {
            let (q, r) = value.div_small(1_000_000_000);
            groups.push(r);
            value = q;
        }
        let mut text = groups.pop().unwrap().to_string();
        for group in groups.into_iter().rev() {
            text.push_str(&format!("{group:09}"));
        }
        text
    }
}

impl<'a> AddAssign<&'a BigNat> for BigNat {
    fn add_assign(&mut self, other: &'a BigNat) {
        let len = self.limbs.len().max(other.limbs.len());
        self.limbs.resize(len, 0);
        let mut carry = 0u64;
        for i in 0..len {
            let sum = self.limbs[i] as u64 + other.limbs.get(i).copied().unwrap_or(0) as u64 + carry;
            self.limbs[i] = sum as u32;
            carry = sum >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }
}

impl<'a, 'b> Mul<&'b BigNat> for &'a BigNat {
    type Output = BigNat;
    fn mul(self, other: &'b BigNat) -> BigNat {
        self.mul_impl(other)
    }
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

    fn from_u64(v: u64) -> BigNat {
        BigNat::from_u64(v)
    }

    #[test]
    fn schoolbook_multiplication_matches_reference() {
        for left in [0u64, 1, 2, 999, 123456789, u32::MAX as u64] {
            for right in [0u64, 1, 7, 65535, 4294967295] {
                let actual = &from_u64(left) * &from_u64(right);
                assert_eq!(to_biguint(&actual), BigUint::from(left) * BigUint::from(right));
            }
        }
    }

    #[test]
    fn ntt_multiplication_matches_schoolbook_on_large_operands() {
        // Build two operands comfortably above SCHOOLBOOK_LIMIT.
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for i in 1u32..=600 {
            left = left.mul_small(i.wrapping_mul(2654435761).max(1));
            right = right.mul_small((601 - i).wrapping_mul(40503).max(1));
        }
        assert!(left.limbs.len() > SCHOOLBOOK_LIMIT);
        let via_ntt = left.mul_ntt(&right);
        let via_schoolbook = left.mul_schoolbook(&right);
        assert_eq!(via_ntt, via_schoolbook);
    }

    #[test]
    fn division_matches_multiplication_round_trip() {
        let a = BigNat::pow10(50);
        let b = BigNat { limbs: vec![7919] };
        let (q, r) = a.div_rem(&b);
        let mut reconstructed = &q * &b;
        reconstructed += &r;
        assert_eq!(reconstructed, a);
        assert_eq!(to_biguint(&r), to_biguint(&a) % to_biguint(&b));
    }

    #[test]
    fn decimal_string_matches_reference_for_pow10() {
        assert_eq!(BigNat::pow10(30).to_decimal_string(), format!("1{}", "0".repeat(30)));
    }
}
