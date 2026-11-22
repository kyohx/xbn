//! Arithmetic shared by constant evaluation and the generated program.
use crate::{INTEGER_OVERFLOW, VALUE_ERROR, ZERO_DIVISION};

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

    pub fn evaluate(self, float: bool, a: i64, b: i64) -> Result<i64, i32> {
        use Binary::*;
        if float {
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
            Add => a.checked_add(b),
            Subtract => a.checked_sub(b),
            Multiply => a.checked_mul(b),
            IntegerDivide | Remainder if b == 0 => return Err(ZERO_DIVISION),
            IntegerDivide => a.checked_div(b),
            Remainder if b == -1 => Some(0),
            Remainder => a.checked_rem(b),
            Power if b < 0 => return Err(VALUE_ERROR),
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
