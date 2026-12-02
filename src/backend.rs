//! Big-integer backends: Malachite (always) and GMP via `rug` (feature `gmp`).

use malachite::Natural;
use malachite::base::num::arithmetic::traits::Pow;
use malachite::base::num::logic::traits::SignificantBits;
#[cfg(test)]
use num_bigint::BigUint;
use std::io;

/// Arbitrary-precision natural-number operations used by the computation.
///
/// Every backend runs the same binary-splitting and final-arithmetic code, so a
/// timing difference between backends is a difference in the arithmetic
/// library (multiplication, division, and decimal conversion), not in the
/// algorithm that drives it.
pub(crate) trait Backend: Sized + Send {
    fn zero() -> Self;
    fn one() -> Self;
    fn add_assign(&mut self, other: &Self);
    fn mul_small(&self, factor: u32) -> Self;
    fn mul_small_assign(&mut self, factor: u32);
    fn add_one_assign(&mut self);
    fn mul(&self, other: &Self) -> Self;
    fn add(&self, other: &Self) -> Self;
    fn pow10(exponent: u64) -> Self;
    fn into_mul(self, other: Self) -> Self;
    fn into_div(self, other: Self) -> Self;
    fn to_decimal(&self) -> String;
    fn bits(&self) -> u64;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackendKind {
    Malachite,
    #[cfg(feature = "gmp")]
    Gmp,
}

impl BackendKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Malachite => "malachite",
            #[cfg(feature = "gmp")]
            Self::Gmp => "gmp",
        }
    }

    pub(crate) fn available() -> &'static [BackendKind] {
        &[
            Self::Malachite,
            #[cfg(feature = "gmp")]
            Self::Gmp,
        ]
    }

    pub(crate) fn parse(value: &str) -> io::Result<Self> {
        match value {
            "malachite" => Ok(Self::Malachite),
            #[cfg(feature = "gmp")]
            "gmp" => Ok(Self::Gmp),
            #[cfg(not(feature = "gmp"))]
            "gmp" => Err(io::Error::other(
                "the gmp backend requires a build with --features gmp",
            )),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backend must be malachite or gmp",
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BigNat(Natural);

impl Backend for BigNat {
    fn zero() -> Self {
        Self(Natural::from(0u32))
    }

    fn one() -> Self {
        Self(Natural::from(1u32))
    }

    fn add_assign(&mut self, other: &Self) {
        self.0 += &other.0;
    }

    fn mul_small(&self, factor: u32) -> Self {
        Self(&self.0 * Natural::from(factor))
    }

    fn mul_small_assign(&mut self, factor: u32) {
        self.0 *= Natural::from(factor);
    }

    fn add_one_assign(&mut self) {
        self.0 += Natural::from(1u32);
    }

    fn mul(&self, other: &Self) -> Self {
        Self(&self.0 * &other.0)
    }

    fn add(&self, other: &Self) -> Self {
        Self(&self.0 + &other.0)
    }

    fn pow10(exponent: u64) -> Self {
        Self(Natural::from(10u32).pow(exponent))
    }

    fn into_mul(self, other: Self) -> Self {
        Self(self.0 * other.0)
    }

    fn into_div(self, other: Self) -> Self {
        Self(self.0 / other.0)
    }

    fn to_decimal(&self) -> String {
        self.0.to_string()
    }

    fn bits(&self) -> u64 {
        self.0.significant_bits()
    }
}

#[cfg(test)]
impl BigNat {
    pub(crate) fn from_u32(value: u32) -> Self {
        Self(Natural::from(value))
    }

    pub(crate) fn to_biguint(&self) -> BigUint {
        self.0
            .to_string()
            .parse()
            .expect("Natural decimal conversion")
    }
}

/// GMP through the `rug` bindings. Allocations made by GMP go through the C
/// allocator, so the Rust counting allocator does not see them.
#[cfg(feature = "gmp")]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GmpNat(rug::Integer);

#[cfg(feature = "gmp")]
impl Backend for GmpNat {
    fn zero() -> Self {
        Self(rug::Integer::new())
    }

    fn one() -> Self {
        Self(rug::Integer::from(1u32))
    }

    fn add_assign(&mut self, other: &Self) {
        self.0 += &other.0;
    }

    fn mul_small(&self, factor: u32) -> Self {
        Self(rug::Integer::from(&self.0 * factor))
    }

    fn mul_small_assign(&mut self, factor: u32) {
        self.0 *= factor;
    }

    fn add_one_assign(&mut self) {
        self.0 += 1u32;
    }

    fn mul(&self, other: &Self) -> Self {
        Self(rug::Integer::from(&self.0 * &other.0))
    }

    fn add(&self, other: &Self) -> Self {
        Self(rug::Integer::from(&self.0 + &other.0))
    }

    fn pow10(exponent: u64) -> Self {
        let exponent = u32::try_from(exponent).expect("GMP power exponent fits in u32");
        Self(rug::Integer::from(rug::Integer::u_pow_u(10, exponent)))
    }

    fn into_mul(self, other: Self) -> Self {
        Self(self.0 * other.0)
    }

    fn into_div(self, other: Self) -> Self {
        // Both operands are positive, so truncating division equals floor division.
        Self(self.0 / other.0)
    }

    fn to_decimal(&self) -> String {
        self.0.to_string()
    }

    fn bits(&self) -> u64 {
        u64::from(self.0.significant_bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplication_matches_small_integer_arithmetic() {
        for left in 0..500u32 {
            for right in 0..500u32 {
                let actual = BigNat::from_u32(left)
                    .mul(&BigNat::from_u32(right))
                    .to_biguint();
                let expected = BigUint::from(left) * BigUint::from(right);
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn malachite_multiplication_matches_num_bigint_for_large_values() {
        let mut left = BigNat::one();
        let mut right = BigNat::one();
        for i in 1..=400 {
            left = left.mul_small(i);
            right = right.mul_small(401 - i);
        }
        let actual = left.mul(&right).to_biguint();
        let expected = left.to_biguint() * right.to_biguint();
        assert_eq!(actual, expected);
    }
}
