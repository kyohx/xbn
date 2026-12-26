//! Arithmetic shared by constant evaluation and the generated program.
use crate::{INTEGER_OVERFLOW, VALUE_ERROR, ZERO_DIVISION};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum OverflowChecks {
    #[default]
    On,
    Off,
}

// Preserve the existing integer and float tags in Numeric and ArrayUpdate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum NumericMode {
    Checked = 0,
    Float = 1,
    Wrapping = 2,
}

impl NumericMode {
    pub fn new(float: bool, checks: OverflowChecks) -> Self {
        match (float, checks) {
            (true, _) => Self::Float,
            (false, OverflowChecks::On) => Self::Checked,
            (false, OverflowChecks::Off) => Self::Wrapping,
        }
    }

    pub fn from_word(word: i64) -> Result<Self, i32> {
        match word {
            0 => Ok(Self::Checked),
            1 => Ok(Self::Float),
            2 => Ok(Self::Wrapping),
            _ => Err(VALUE_ERROR),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    IntegerDivide,
    Remainder,
    Power,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
}

impl Binary {
    pub fn from_word(value: i64) -> Option<Self> {
        use Binary::*;
        const ALL: &[Binary] = &[
            Add,
            Subtract,
            Multiply,
            Divide,
            IntegerDivide,
            Remainder,
            Power,
            Equal,
            NotEqual,
            Less,
            LessEqual,
            Greater,
            GreaterEqual,
            BitAnd,
            BitOr,
            BitXor,
            ShiftLeft,
            ShiftRight,
        ];
        ALL.get(usize::try_from(value).ok()?).copied()
    }

    pub fn evaluate(self, mode: NumericMode, a: i64, b: i64) -> Result<i64, i32> {
        use Binary::*;
        if mode == NumericMode::Float {
            let (a, b) = (f64::from_bits(a as u64), f64::from_bits(b as u64));
            let result = match self {
                Equal => return Ok((a == b).into()),
                NotEqual => return Ok((a != b).into()),
                Less => return Ok((a < b).into()),
                LessEqual => return Ok((a <= b).into()),
                Greater => return Ok((a > b).into()),
                GreaterEqual => return Ok((a >= b).into()),
                Add => a + b,
                Subtract => a - b,
                Multiply => a * b,
                Divide => a / b,
                Power => a.powf(b),
                IntegerDivide | Remainder | BitAnd | BitOr | BitXor | ShiftLeft | ShiftRight => {
                    return Err(VALUE_ERROR);
                }
            };
            return Ok(result.to_bits() as i64);
        }
        match self {
            Add if mode == NumericMode::Wrapping => Some(a.wrapping_add(b)),
            Subtract if mode == NumericMode::Wrapping => Some(a.wrapping_sub(b)),
            Multiply if mode == NumericMode::Wrapping => Some(a.wrapping_mul(b)),
            Add => a.checked_add(b),
            Subtract => a.checked_sub(b),
            Multiply => a.checked_mul(b),
            IntegerDivide | Remainder if b == 0 => return Err(ZERO_DIVISION),
            IntegerDivide if mode == NumericMode::Wrapping => Some(a.wrapping_div(b)),
            IntegerDivide => a.checked_div(b),
            Remainder if b == -1 => Some(0),
            Remainder => a.checked_rem(b),
            Power if b < 0 => return Err(VALUE_ERROR),
            Power if mode == NumericMode::Wrapping => Some(wrapping_power(a, b)),
            Power if b > u32::MAX as i64 => match a {
                0 | 1 => Some(a),
                -1 => Some(if b % 2 == 0 { 1 } else { -1 }),
                _ => None,
            },
            Power => a.checked_pow(b as u32),
            Equal => Some((a == b).into()),
            NotEqual => Some((a != b).into()),
            Less => Some((a < b).into()),
            LessEqual => Some((a <= b).into()),
            Greater => Some((a > b).into()),
            GreaterEqual => Some((a >= b).into()),
            BitAnd => Some(a & b),
            BitOr => Some(a | b),
            BitXor => Some(a ^ b),
            ShiftLeft | ShiftRight if !(0..64).contains(&b) => return Err(VALUE_ERROR),
            ShiftLeft => Some(a << b),
            ShiftRight => Some(a >> b),
            Divide => return Err(VALUE_ERROR),
        }
        .ok_or(INTEGER_OVERFLOW)
    }
}

// The exponent is nonnegative and may exceed u32::MAX. Keep all its bits.
fn wrapping_power(mut base: i64, mut exponent: i64) -> i64 {
    let mut result = 1i64;
    while exponent > 0 {
        if exponent & 1 != 0 {
            result = result.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exponent >>= 1;
    }
    result
}
