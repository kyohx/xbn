use super::*;

pub(in crate::collections) fn display_float(value: f64) -> String {
    let mut display = value.to_string();
    if value.is_finite() && !display.contains('.') {
        display.push_str(".0");
    }
    display
}

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let word = || args.word(0);
    let from_float = |value: f64| value.to_bits() as Word;
    let float = || f64::from_bits(word() as u64);
    match op {
        Numeric => xb_abi::numeric::Binary::from_word(word())
            .ok_or(VALUE_ERROR)?
            .evaluate(args.word(1) != 0, args.word(2), args.word(3)),
        BitNot => Ok(!word()),
        FloatNegate => Ok(word() ^ Word::MIN),
        IntToFloat => Ok(from_float(word() as f64)),
        IntCast => {
            if args.word(1) == xb_abi::PRINT_FLOAT {
                let value = float().trunc();
                if !value.is_finite() {
                    return Err(VALUE_ERROR);
                }
                if value < Word::MIN as f64 || value >= -(Word::MIN as f64) {
                    return Err(xb_abi::INTEGER_OVERFLOW);
                }
                Ok(value as Word)
            } else {
                args.text(0).trim_ascii().parse().map_err(|_| VALUE_ERROR)
            }
        }
        FloatCast => args
            .text(0)
            .trim_ascii()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(from_float)
            .ok_or(VALUE_ERROR),
        BoolCast => Ok(Word::from(match args.word(1) {
            xb_abi::PRINT_FLOAT => float() != 0.0,
            xb_abi::PRINT_TEXT => !args.text(0).is_empty(),
            xb_abi::PRINT_ARRAY => {
                let array = args.get(0);
                let Object::Array(array) = &*array else {
                    unreachable!()
                };
                !array.elements.is_empty()
            }
            _ => word() != 0,
        })),
        StrCast => {
            let mut display = Vec::new();
            // The supplied tag and word come from a statically typed scalar value.
            unsafe { print_value(&mut display, args.word(1), word()) }?;
            Ok(text(String::from_utf8(display).map_err(|_| VALUE_ERROR)?))
        }
        MathFloor => Ok(from_float(float().floor())),
        MathCeil => Ok(from_float(float().ceil())),
        MathRound => Ok(from_float(float().round())),
        MathAbsInt => word().checked_abs().ok_or(xb_abi::INTEGER_OVERFLOW),
        MathAbsFloat => Ok(from_float(float().abs())),
        MathSqrt => Ok(from_float(float().sqrt())),
        MathSin => Ok(from_float(float().sin())),
        MathCos => Ok(from_float(float().cos())),
        MathTan => Ok(from_float(float().tan())),
        _ => Err(VALUE_ERROR),
    }
}

// Keep the extended math entry point separate from numeric operators. Scalar programs
// need not dispatch through this match or link the extra transcendental functions.
pub(super) fn math(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    let w = |i| args.word(i);
    let f = |i| f64::from_bits(w(i) as u64);
    let value = match op {
        MathLog => f(0).ln(),
        MathLog10 => f(0).log10(),
        MathExp => f(0).exp(),
        MathPow => f(0).powf(f(1)),
        MathAtan2 => f(0).atan2(f(1)),
        MathMinInt => return Ok(w(0).min(w(1))),
        MathMaxInt => return Ok(w(0).max(w(1))),
        MathClampInt => {
            let (x, lo, hi) = (w(0), w(1), w(2));
            if lo > hi {
                return Err(VALUE_ERROR);
            }
            return Ok(x.clamp(lo, hi));
        }
        MathMinFloat | MathMaxFloat => {
            let (a, b) = (f(0), f(1));
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else {
                // Unlike ordinary comparisons, total_cmp orders -0.0 before +0.0.
                match (a.total_cmp(&b), op) {
                    (std::cmp::Ordering::Less, MathMinFloat)
                    | (std::cmp::Ordering::Greater, MathMaxFloat) => a,
                    _ => b,
                }
            }
        }
        MathClampFloat => {
            let (x, lo, hi) = (f(0), f(1), f(2));
            if lo > hi {
                return Err(VALUE_ERROR);
            }
            if lo.is_nan() || hi.is_nan() {
                f64::NAN
            } else if x < lo {
                lo
            } else if x > hi {
                hi
            } else {
                x
            }
        }
        _ => return Err(VALUE_ERROR),
    };
    Ok(value.to_bits() as Word)
}

thread_local! {
    static RANDOM_STATE: std::cell::Cell<u64> = std::cell::Cell::new(
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64) ^ u64::from(std::process::id())
    );
}

fn next() -> u64 {
    // SplitMix64 with fixed wrapping arithmetic gives the same seeded sequence on all targets.
    RANDOM_STATE.with(|state| {
        let value = state.get().wrapping_add(0x9e3779b97f4a7c15);
        state.set(value);
        let mixed = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d049bb133111eb);
        mixed ^ (mixed >> 31)
    })
}

pub(super) fn random(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    match op {
        Operation::RandomSeed => {
            RANDOM_STATE.with(|state| state.set(args.word(0) as u64));
            Ok(0)
        }
        Operation::RandomFloat => {
            Ok((((next() >> 11) as f64) / ((1u64 << 53) as f64)).to_bits() as Word)
        }
        Operation::RandomInt => {
            let (min, max) = (args.word(0), args.word(1));
            if min > max {
                return Err(VALUE_ERROR);
            }
            let range = (max as u64).wrapping_sub(min as u64).wrapping_add(1);
            if range == 0 {
                return Ok(next() as Word);
            }
            let threshold = range.wrapping_neg() % range;
            loop {
                let value = next();
                if value >= threshold {
                    return Ok((min as u64).wrapping_add(value % range) as Word);
                }
            }
        }
        _ => Err(VALUE_ERROR),
    }
}
