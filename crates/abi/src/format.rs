//! Shared format grammar for string interpolation and format().
#[derive(Debug, Clone, Copy)]
pub enum Style {
    Default,
    Grouped,
    Decimal(usize),
    Hex(bool),
    Binary,
    Fixed(usize),
    Scientific(usize),
    Align { width: usize, right: bool },
}

impl Style {
    pub fn parse(spec: &str) -> Option<Self> {
        Some(match spec {
            "" => Self::Default,
            "," => Self::Grouped,
            "d" => Self::Decimal(0),
            "x" => Self::Hex(false),
            "X" => Self::Hex(true),
            "b" => Self::Binary,
            _ => {
                let (first, rest) = spec.split_at_checked(1)?;
                match first {
                    "<" | ">" => Self::Align {
                        width: width(rest)?,
                        right: first == ">",
                    },
                    "." if rest.ends_with('f') => Self::Fixed(width(rest.strip_suffix('f')?)?),
                    "." if rest.ends_with('e') => Self::Scientific(width(rest.strip_suffix('e')?)?),
                    "0" => Self::Decimal(width(rest.strip_suffix('d')?)?),
                    _ => return None,
                }
            }
        })
    }

    pub fn accepts(self, tag: i64) -> bool {
        use crate::{PRINT_FLOAT, PRINT_INT};
        match self {
            Self::Default | Self::Align { .. } => true,
            Self::Grouped => matches!(tag, PRINT_INT | PRINT_FLOAT),
            Self::Decimal(_) | Self::Hex(_) | Self::Binary => tag == PRINT_INT,
            Self::Fixed(_) | Self::Scientific(_) => tag == PRINT_FLOAT,
        }
    }
}

fn width(number: &str) -> Option<usize> {
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Cap individual widths and precision so a literal cannot grow without bound.
    number
        .parse::<usize>()
        .ok()
        .filter(|value| *value <= 10_000)
}
