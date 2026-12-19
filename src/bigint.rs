//! Arbitrary-precision signed integers backing the JavaScript BigInt type.
//!
//! Magnitudes are stored as little-endian base 2^32 limbs. Values are
//! immutable; operations return new handles, which keeps `JsValue` compact
//! (a single `Rc` pointer) and matches JavaScript BigInt semantics.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Repr {
    negative: bool,
    limbs: Vec<u32>,
}

#[derive(Clone)]
pub struct BigInt(Rc<Repr>);

impl PartialEq for BigInt {
    fn eq(&self, other: &Self) -> bool {
        if Rc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        self.0.negative == other.0.negative && self.0.limbs == other.0.limbs
    }
}

impl Eq for BigInt {}

impl Hash for BigInt {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.negative.hash(state);
        self.0.limbs.hash(state);
    }
}

impl std::fmt::Debug for BigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}n", self.to_decimal_string())
    }
}

impl std::fmt::Display for BigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_decimal_string())
    }
}

fn trim(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

fn normalized(negative: bool, mut limbs: Vec<u32>) -> BigInt {
    trim(&mut limbs);
    BigInt(Rc::new(Repr {
        negative: negative && !limbs.is_empty(),
        limbs,
    }))
}

fn cmp_abs(a: &[u32], b: &[u32]) -> Ordering {
    match a.len().cmp(&b.len()) {
        Ordering::Equal => {
            for index in (0..a.len()).rev() {
                match a[index].cmp(&b[index]) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            Ordering::Equal
        }
        other => other,
    }
}

fn add_abs(a: &[u32], b: &[u32]) -> Vec<u32> {
    let len = a.len().max(b.len());
    let mut out = Vec::with_capacity(len + 1);
    let mut carry = 0u64;
    for index in 0..len {
        let sum = a.get(index).copied().unwrap_or(0) as u64
            + b.get(index).copied().unwrap_or(0) as u64
            + carry;
        out.push(sum as u32);
        carry = sum >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

fn sub_abs(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (index, &limb) in a.iter().enumerate() {
        let left = limb as i64;
        let right = b.get(index).copied().unwrap_or(0) as i64 + borrow;
        let mut value = left - right;
        if value < 0 {
            value += 1i64 << 32;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(value as u32);
    }
    debug_assert_eq!(borrow, 0);
    trim(&mut out);
    out
}

fn add_small(mut limbs: Vec<u32>, value: u32) -> Vec<u32> {
    let mut carry = value as u64;
    let mut index = 0;
    while carry != 0 {
        if index == limbs.len() {
            limbs.push(0);
        }
        let sum = limbs[index] as u64 + carry;
        limbs[index] = sum as u32;
        carry = sum >> 32;
        index += 1;
    }
    limbs
}

fn mul_small(limbs: &[u32], factor: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(limbs.len() + 1);
    let mut carry = 0u64;
    for &limb in limbs {
        let value = limb as u64 * factor as u64 + carry;
        out.push(value as u32);
        carry = value >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    trim(&mut out);
    out
}

fn div_small(limbs: &[u32], divisor: u32) -> (Vec<u32>, u32) {
    let mut quotient = vec![0u32; limbs.len()];
    let mut remainder = 0u64;
    for index in (0..limbs.len()).rev() {
        let value = (remainder << 32) | limbs[index] as u64;
        quotient[index] = (value / divisor as u64) as u32;
        remainder = value % divisor as u64;
    }
    trim(&mut quotient);
    (quotient, remainder as u32)
}

fn mul_abs(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &left) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &right) in b.iter().enumerate() {
            let index = i + j;
            let value = out[index] as u64 + left as u64 * right as u64 + carry;
            out[index] = value as u32;
            carry = value >> 32;
        }
        let mut index = i + b.len();
        while carry != 0 {
            let value = out[index] as u64 + carry;
            out[index] = value as u32;
            carry = value >> 32;
            index += 1;
        }
    }
    trim(&mut out);
    out
}

fn bit_len(limbs: &[u32]) -> usize {
    match limbs.last() {
        Some(&top) if top != 0 => (limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        _ => 0,
    }
}

fn get_bit(limbs: &[u32], bit: usize) -> bool {
    limbs
        .get(bit / 32)
        .is_some_and(|limb| (limb >> (bit % 32)) & 1 != 0)
}

fn set_bit(limbs: &mut [u32], bit: usize) {
    limbs[bit / 32] |= 1 << (bit % 32);
}

fn shl_abs(limbs: &[u32], shift: usize) -> Vec<u32> {
    if limbs.is_empty() || shift == 0 {
        return limbs.to_vec();
    }
    let words = shift / 32;
    let bits = shift % 32;
    let mut out = vec![0u32; limbs.len() + words + 1];
    if bits == 0 {
        out[words..words + limbs.len()].copy_from_slice(limbs);
    } else {
        let mut carry = 0u32;
        for (index, &limb) in limbs.iter().enumerate() {
            out[index + words] = (limb << bits) | carry;
            carry = limb >> (32 - bits);
        }
        out[words + limbs.len()] = carry;
    }
    trim(&mut out);
    out
}

fn shr_abs(limbs: &[u32], shift: usize) -> (Vec<u32>, bool) {
    if shift == 0 || limbs.is_empty() {
        return (limbs.to_vec(), false);
    }
    let words = shift / 32;
    if words >= limbs.len() {
        return (Vec::new(), !limbs.is_empty());
    }
    let bits = shift % 32;
    let mut lost = limbs[..words].iter().any(|&limb| limb != 0);
    let mut out = vec![0u32; limbs.len() - words];
    if bits == 0 {
        out.copy_from_slice(&limbs[words..]);
    } else {
        for index in 0..out.len() {
            let low = limbs[words + index] >> bits;
            let high = limbs
                .get(words + index + 1)
                .map(|value| value << (32 - bits))
                .unwrap_or(0);
            out[index] = low | high;
        }
        if limbs[words] & ((1u32 << bits) - 1) != 0 {
            lost = true;
        }
    }
    trim(&mut out);
    (out, lost)
}

fn div_rem_abs(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    debug_assert!(!b.is_empty());
    if cmp_abs(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    let bits = bit_len(a);
    let mut quotient = vec![0u32; a.len()];
    let mut remainder: Vec<u32> = Vec::new();
    for bit in (0..bits).rev() {
        remainder = shl_abs(&remainder, 1);
        if get_bit(a, bit) {
            remainder = add_small(remainder, 1);
        }
        if cmp_abs(&remainder, b) != Ordering::Less {
            remainder = sub_abs(&remainder, b);
            set_bit(&mut quotient, bit);
        }
    }
    trim(&mut quotient);
    trim(&mut remainder);
    (quotient, remainder)
}

fn twos_complement(limbs: &[u32], negative: bool, len: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(len);
    for index in 0..len {
        let limb = limbs.get(index).copied().unwrap_or(0);
        out.push(if negative { !limb } else { limb });
    }
    if negative {
        for limb in &mut out {
            let (next, carry) = limb.overflowing_add(1);
            *limb = next;
            if !carry {
                break;
            }
        }
    }
    out
}

fn from_twos_complement(mut limbs: Vec<u32>, negative: bool) -> BigInt {
    if negative {
        for limb in &mut limbs {
            *limb = !*limb;
        }
        limbs = add_small(limbs, 1);
    }
    normalized(negative, limbs)
}

impl BigInt {
    pub fn zero() -> Self {
        normalized(false, Vec::new())
    }

    pub fn one() -> Self {
        normalized(false, vec![1])
    }

    pub fn is_zero(&self) -> bool {
        self.0.limbs.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.0.negative
    }

    pub fn bit_len(&self) -> usize {
        bit_len(&self.0.limbs)
    }

    pub fn as_i64_exact(&self) -> Option<i64> {
        if self.0.limbs.len() > 2 {
            return None;
        }
        let magnitude = self.0.limbs.first().copied().unwrap_or(0) as u64
            | ((self.0.limbs.get(1).copied().unwrap_or(0) as u64) << 32);
        if self.0.negative {
            if magnitude == 1u64 << 63 {
                Some(i64::MIN)
            } else if magnitude <= i64::MAX as u64 {
                Some(-(magnitude as i64))
            } else {
                None
            }
        } else if magnitude <= i64::MAX as u64 {
            Some(magnitude as i64)
        } else {
            None
        }
    }

    pub fn from_u64(value: u64) -> Self {
        normalized(false, vec![value as u32, (value >> 32) as u32])
    }

    pub fn from_i64(value: i64) -> Self {
        if value < 0 {
            let magnitude = value.unsigned_abs();
            normalized(true, vec![magnitude as u32, (magnitude >> 32) as u32])
        } else {
            Self::from_u64(value as u64)
        }
    }

    pub fn from_u32(value: u32) -> Self {
        normalized(false, vec![value])
    }

    pub fn from_f64(value: f64) -> Option<Self> {
        if !value.is_finite() || value.fract() != 0.0 {
            return None;
        }
        if value == 0.0 {
            return Some(Self::zero());
        }
        let negative = value < 0.0;
        let bits = value.abs().to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023;
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let shift = exponent - 52;
        let magnitude = if shift >= 0 {
            if shift > 1_000_000 {
                return None;
            }
            shl_abs(&[mantissa as u32, (mantissa >> 32) as u32], shift as usize)
        } else {
            let right = (-shift) as usize;
            let low = if right >= 64 {
                0u64
            } else if right == 0 {
                mantissa
            } else {
                mantissa >> right
            };
            if (low as u32) | ((low >> 32) as u32) == 0 {
                Vec::new()
            } else {
                vec![low as u32, (low >> 32) as u32]
            }
        };
        Some(normalized(negative, magnitude))
    }

    /// Parse the digits of a JavaScript BigInt literal (radix prefixes kept,
    /// trailing `n` and numeric separators already removed by the lexer).
    pub fn from_literal(raw: &str) -> Option<Self> {
        let (radix, digits) = if let Some(rest) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            (16, rest)
        } else if let Some(rest) = raw.strip_prefix("0o").or_else(|| raw.strip_prefix("0O")) {
            (8, rest)
        } else if let Some(rest) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
            (2, rest)
        } else {
            (10, raw)
        };
        Self::parse_radix(digits, radix)
    }

    pub fn parse_radix(raw: &str, radix: u32) -> Option<Self> {
        let mut text = raw;
        let mut negative = false;
        if let Some(rest) = text.strip_prefix('-') {
            negative = true;
            text = rest;
        } else if let Some(rest) = text.strip_prefix('+') {
            text = rest;
        }
        if text.is_empty() {
            return None;
        }
        let mut limbs: Vec<u32> = Vec::new();
        let mut digits = 0;
        for ch in text.chars() {
            if ch == '_' {
                continue;
            }
            let digit = ch.to_digit(radix)?;
            if digits > 0 || digit != 0 {
                limbs = mul_small(&limbs, radix);
                if digit != 0 {
                    limbs = add_small(limbs, digit);
                }
            }
            digits += 1;
        }
        if digits == 0 {
            return None;
        }
        Some(normalized(negative, limbs))
    }

    pub fn to_decimal_string(&self) -> String {
        if self.is_zero() {
            return "0".into();
        }
        let mut limbs = self.0.limbs.clone();
        let mut parts: Vec<u32> = Vec::new();
        while !limbs.is_empty() {
            let (quotient, remainder) = div_small(&limbs, 1_000_000_000);
            parts.push(remainder);
            limbs = quotient;
        }
        let mut out = String::new();
        if self.0.negative {
            out.push('-');
        }
        if let Some(last) = parts.pop() {
            out.push_str(&last.to_string());
        }
        while let Some(part) = parts.pop() {
            out.push_str(&format!("{part:09}"));
        }
        out
    }

    pub fn to_string_radix(&self, radix: u32) -> String {
        if radix == 10 {
            return self.to_decimal_string();
        }
        if self.is_zero() {
            return "0".into();
        }
        let mut limbs = self.0.limbs.clone();
        let mut digits = Vec::new();
        while !limbs.is_empty() {
            let (quotient, remainder) = div_small(&limbs, radix);
            let ch = char::from_digit(remainder, radix).unwrap_or('0');
            digits.push(ch);
            limbs = quotient;
        }
        let mut out = String::new();
        if self.0.negative {
            out.push('-');
        }
        out.extend(digits.into_iter().rev());
        out
    }

    pub fn to_u64(&self) -> u64 {
        if self.0.negative {
            let magnitude = self.to_u128_abs() as u64;
            magnitude.wrapping_neg()
        } else {
            self.to_u128_abs() as u64
        }
    }

    pub fn to_i64(&self) -> i64 {
        self.to_u64() as i64
    }

    fn to_u128_abs(&self) -> u128 {
        let low = self.0.limbs.first().copied().unwrap_or(0) as u128;
        let high = self.0.limbs.get(1).copied().unwrap_or(0) as u128;
        let third = self.0.limbs.get(2).copied().unwrap_or(0) as u128;
        let fourth = self.0.limbs.get(3).copied().unwrap_or(0) as u128;
        low | (high << 32) | (third << 64) | (fourth << 96)
    }

    pub fn to_f64(&self) -> f64 {
        if self.is_zero() {
            return 0.0;
        }
        let mut value = 0.0f64;
        for &limb in self.0.limbs.iter().rev() {
            value = value * 4294967296.0 + limb as f64;
        }
        if self.0.negative { -value } else { value }
    }

    pub fn to_usize(&self) -> Option<usize> {
        if self.0.negative || self.0.limbs.len() > 2 {
            return None;
        }
        let value = self.to_u64();
        usize::try_from(value).ok()
    }

    pub fn neg(&self) -> Self {
        normalized(!self.0.negative, self.0.limbs.clone())
    }

    pub fn abs(&self) -> Self {
        normalized(false, self.0.limbs.clone())
    }

    pub fn add(&self, other: &Self) -> Self {
        if self.0.negative == other.0.negative {
            return normalized(
                self.0.negative,
                add_abs(&self.0.limbs, &other.0.limbs),
            );
        }
        match cmp_abs(&self.0.limbs, &other.0.limbs) {
            Ordering::Equal => Self::zero(),
            Ordering::Greater => normalized(
                self.0.negative,
                sub_abs(&self.0.limbs, &other.0.limbs),
            ),
            Ordering::Less => normalized(
                other.0.negative,
                sub_abs(&other.0.limbs, &self.0.limbs),
            ),
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    pub fn mul(&self, other: &Self) -> Self {
        normalized(
            self.0.negative != other.0.negative,
            mul_abs(&self.0.limbs, &other.0.limbs),
        )
    }

    pub fn div_rem(&self, other: &Self) -> Option<(Self, Self)> {
        if other.is_zero() {
            return None;
        }
        let (quotient, remainder) = div_rem_abs(&self.0.limbs, &other.0.limbs);
        Some((
            normalized(self.0.negative != other.0.negative, quotient),
            normalized(self.0.negative, remainder),
        ))
    }

    pub fn div(&self, other: &Self) -> Option<Self> {
        self.div_rem(other).map(|(q, _)| q)
    }

    pub fn rem(&self, other: &Self) -> Option<Self> {
        self.div_rem(other).map(|(_, r)| r)
    }

    pub fn pow(&self, exponent: &Self) -> Option<Self> {
        if exponent.0.negative {
            return None;
        }
        let exp = exponent.to_usize()?;
        let mut result = Self::one();
        let mut base = self.clone();
        let mut exp = exp;
        while exp > 0 {
            if exp & 1 != 0 {
                result = result.mul(&base);
            }
            exp >>= 1;
            if exp > 0 {
                base = base.mul(&base);
            }
        }
        Some(result)
    }

    pub fn bitnot(&self) -> Self {
        self.add(&Self::one()).neg()
    }

    pub fn bitand(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a & b, |a, b| a && b)
    }

    pub fn bitor(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a | b, |a, b| a || b)
    }

    pub fn bitxor(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a ^ b, |a, b| a != b)
    }

    fn bitwise(
        &self,
        other: &Self,
        op: impl Fn(u32, u32) -> u32,
        negative: impl Fn(bool, bool) -> bool,
    ) -> Self {
        let len = self.0.limbs.len().max(other.0.limbs.len()) + 1;
        let left = twos_complement(&self.0.limbs, self.0.negative, len);
        let right = twos_complement(&other.0.limbs, other.0.negative, len);
        let mut result: Vec<u32> = left
            .iter()
            .zip(right.iter())
            .map(|(&a, &b)| op(a, b))
            .collect();
        let negative = negative(self.0.negative, other.0.negative);
        let _ = &mut result;
        from_twos_complement(result, negative)
    }

    pub fn shl(&self, shift: usize) -> Self {
        if self.is_zero() || shift == 0 {
            return self.clone();
        }
        normalized(self.0.negative, shl_abs(&self.0.limbs, shift))
    }

    pub fn shr(&self, shift: usize) -> Self {
        if shift == 0 || self.is_zero() {
            return self.clone();
        }
        if !self.0.negative {
            let (limbs, _) = shr_abs(&self.0.limbs, shift);
            return normalized(false, limbs);
        }
        let (mut limbs, lost) = shr_abs(&self.0.limbs, shift);
        if lost {
            limbs = add_small(limbs, 1);
        }
        normalized(true, limbs)
    }

    pub fn as_uint_n(&self, bits: usize) -> Self {
        if bits == 0 {
            return Self::zero();
        }
        let mask_limbs = bits.div_ceil(32);
        let extra_bits = bits % 32;
        let mut limbs = twos_complement(
            &self.0.limbs,
            self.0.negative,
            self.0.limbs.len().max(mask_limbs) + 1,
        );
        limbs.truncate(mask_limbs);
        if extra_bits != 0
            && let Some(last) = limbs.last_mut()
        {
            *last &= (1u32 << extra_bits) - 1;
        }
        normalized(false, limbs)
    }

    pub fn as_int_n(&self, bits: usize) -> Self {
        if bits == 0 {
            return Self::zero();
        }
        let unsigned = self.as_uint_n(bits);
        let sign_bit = bits - 1;
        if get_bit(&unsigned.0.limbs, sign_bit) {
            // Subtract 2^bits.
            let modulus = Self::one().shl(bits);
            unsigned.sub(&modulus)
        } else {
            unsigned
        }
    }

    pub fn cmp_f64(&self, value: f64) -> Option<Ordering> {
        if value.is_nan() {
            return None;
        }
        if value == f64::INFINITY {
            return Some(Ordering::Less);
        }
        if value == f64::NEG_INFINITY {
            return Some(Ordering::Greater);
        }
        if value.fract() == 0.0 {
            return Self::from_f64(value).map(|other| self.cmp(&other));
        }
        let lower = value.floor();
        let owned = Self::from_f64(lower)?;
        match self.cmp(&owned) {
            Ordering::Equal => {
                if value > lower {
                    Some(Ordering::Less)
                } else {
                    Some(Ordering::Equal)
                }
            }
            other => Some(other),
        }
    }
}

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.0.negative, other.0.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_abs(&self.0.limbs, &other.0.limbs),
            (true, true) => cmp_abs(&other.0.limbs, &self.0.limbs),
        }
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
