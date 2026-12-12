//! Deterministic fixed-point primitives.
//!
//! Every value that participates in sync, undo or replay must be exactly
//! reproducible across machines. Floating point arithmetic is not, so the
//! model layer stores geometry as `Fixed`: an `i64` scaled by 1_000_000.

use std::fmt;
use std::ops::{Add, Div, Mul, Neg, Sub};

use serde::{Deserialize, Serialize};

/// Number of fractional units per whole unit.
pub const FIXED_SCALE: i64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Fixed(i64);

impl Fixed {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(FIXED_SCALE);
    pub const MIN: Self = Self(i64::MIN);
    pub const MAX: Self = Self(i64::MAX);

    pub const fn from_raw(raw: i64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> i64 {
        self.0
    }

    pub fn from_f64(value: f64) -> Self {
        if !value.is_finite() {
            return Self::ZERO;
        }
        let scaled = value * FIXED_SCALE as f64;
        Self(scaled.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64)
    }

    pub fn from_f32(value: f32) -> Self {
        Self::from_f64(value as f64)
    }

    pub fn to_f64(self) -> f64 {
        self.0 as f64 / FIXED_SCALE as f64
    }

    pub fn to_f32(self) -> f32 {
        self.to_f64() as f32
    }

    pub fn saturating_mul(self, rhs: Self) -> Self {
        let scaled = self.0 as i128 * rhs.0 as i128 / FIXED_SCALE as i128;
        Self(scaled.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    pub fn saturating_div(self, rhs: Self) -> Self {
        if rhs.0 == 0 {
            return if self.0 >= 0 { Self::MAX } else { Self::MIN };
        }
        let numerator = self.0 as i128 * FIXED_SCALE as i128;
        let quotient = numerator / rhs.0 as i128;
        Self(quotient.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    pub fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    pub fn min(self, rhs: Self) -> Self {
        Self(self.0.min(rhs.0))
    }

    pub fn max(self, rhs: Self) -> Self {
        Self(self.0.max(rhs.0))
    }

    pub fn clamp(self, low: Self, high: Self) -> Self {
        Self(self.0.clamp(low.0, high.0))
    }

    pub fn is_negative(self) -> bool {
        self.0 < 0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Add for Fixed {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_add(rhs.0))
    }
}

impl Sub for Fixed {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_sub(rhs.0))
    }
}

impl Mul for Fixed {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self::Output {
        self.saturating_mul(rhs)
    }
}

impl Div for Fixed {
    type Output = Self;

    fn div(self, rhs: Self) -> Self::Output {
        self.saturating_div(rhs)
    }
}

impl Neg for Fixed {
    type Output = Self;

    fn neg(self) -> Self::Output {
        Self(self.0.saturating_neg())
    }
}

impl Default for Fixed {
    fn default() -> Self {
        Self::ZERO
    }
}

impl fmt::Display for Fixed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / FIXED_SCALE;
        let fraction = (self.0 % FIXED_SCALE).abs();
        write!(f, "{whole}.{fraction:06}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_round_trips() {
        let value = Fixed::from_f64(12.345678);
        assert_eq!(value.raw(), 12_345_678);
        assert!((value.to_f64() - 12.345678).abs() < 1e-9);
    }

    #[test]
    fn multiplication_is_exact_and_quantized() {
        let a = Fixed::from_f64(0.1);
        let b = Fixed::from_f64(0.2);
        assert_eq!((a * b).raw(), 20_000);
    }

    #[test]
    fn division_handles_zero_deterministically() {
        assert_eq!(Fixed::ONE / Fixed::ZERO, Fixed::MAX);
        assert_eq!(
            Fixed::from_f64(1.0) / Fixed::from_f64(4.0),
            Fixed::from_f64(0.25)
        );
    }
}
