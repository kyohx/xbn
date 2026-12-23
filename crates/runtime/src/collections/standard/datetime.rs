use super::*;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, TimeDelta, TimeZone, Timelike, Utc};
use xb_abi::standard::{ZONE_LOCAL, ZONE_UTC};

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    use Operation::*;
    match op {
        DateToday => Ok(date_record(Local::now().date_naive())),
        DateNow => Ok(instant(Utc::now())),
        DateConstruct => date(args).map(date_record),
        DateFromInstant => {
            let value = get_instant(args, 0);
            let date = if utc_zone(args, 1)? {
                value.date_naive()
            } else {
                value.with_timezone(&Local).date_naive()
            };
            if !(1..=9999).contains(&date.year()) {
                return Err(VALUE_ERROR);
            }
            Ok(date_record(date))
        }
        TimeConstruct => {
            let time = time(args, 0)?;
            Ok(record(
                PublicType::Time,
                vec![
                    Value::Word(time.hour().into()),
                    Value::Word(time.minute().into()),
                    Value::Word(time.second().into()),
                ],
            ))
        }
        DateTimeLocal | DateTimeUtc | DateTimeInZone => {
            let value = date(args)?.and_time(time(args, 3)?);
            let utc = if op == DateTimeUtc || utc_zone(args, 6)? {
                value.and_utc()
            } else {
                Local
                    .from_local_datetime(&value)
                    .single()
                    .ok_or(VALUE_ERROR)?
                    .to_utc()
            };
            valid_instant(utc)
        }
        DateFormat | DateFormatUtc | DateFormatInZone => {
            let value = get_instant(args, 0);
            let pattern = args.text(1);
            validate_format(&pattern)?;
            if op == DateFormatUtc || utc_zone(args, 2)? {
                Ok(text(value.format(&pattern).to_string()))
            } else {
                Ok(text(
                    value.with_timezone(&Local).format(&pattern).to_string(),
                ))
            }
        }
        DateParseRfc3339 => parse_rfc3339(&args.text(0)),
        DateFormatRfc3339 => Ok(text(get_instant(args, 0).to_rfc3339())),
        DurationDays | DurationHours | DurationSeconds => {
            let duration = match op {
                DurationDays => TimeDelta::try_days(args.word(0)),
                DurationHours => TimeDelta::try_hours(args.word(0)),
                _ => {
                    let seconds = f64::from_bits(args.word(0) as u64);
                    if !seconds.is_finite() {
                        return Err(VALUE_ERROR);
                    }
                    if seconds.abs() > TimeDelta::MAX.as_seconds_f64() {
                        return Err(SIZE_OVERFLOW);
                    }
                    let integral = seconds.trunc() as i64;
                    let nanoseconds = (seconds.fract() * 1e9).round() as i64;
                    let seconds = integral + nanoseconds.div_euclid(1_000_000_000);
                    TimeDelta::new(seconds, nanoseconds.rem_euclid(1_000_000_000) as u32)
                }
            }
            .ok_or(SIZE_OVERFLOW)?;
            Ok(delta(duration))
        }
        DurationTotal => Ok(get_delta(args, 0).as_seconds_f64().to_bits() as Word),
        DateAddDuration => valid_instant(
            get_instant(args, 0)
                .checked_add_signed(get_delta(args, 1))
                .ok_or(SIZE_OVERFLOW)?,
        ),
        DateSubtractDuration => valid_instant(
            get_instant(args, 0)
                .checked_sub_signed(get_delta(args, 1))
                .ok_or(SIZE_OVERFLOW)?,
        ),
        DateDifference => Ok(delta(
            get_instant(args, 0).signed_duration_since(get_instant(args, 1)),
        )),
        DurationAdd => get_delta(args, 0)
            .checked_add(&get_delta(args, 1))
            .map(delta)
            .ok_or(SIZE_OVERFLOW),
        DurationSubtract => get_delta(args, 0)
            .checked_sub(&get_delta(args, 1))
            .map(delta)
            .ok_or(SIZE_OVERFLOW),
        _ => Err(VALUE_ERROR),
    }
}

fn utc_zone(args: Arguments<'_>, index: usize) -> Result<bool, i32> {
    match args.0.get(index).copied().unwrap_or(ZONE_LOCAL) {
        ZONE_LOCAL => Ok(false),
        ZONE_UTC => Ok(true),
        _ => Err(VALUE_ERROR),
    }
}

fn unsigned(args: Arguments<'_>, index: usize) -> Result<u32, i32> {
    u32::try_from(args.word(index)).map_err(|_| VALUE_ERROR)
}

fn date(args: Arguments<'_>) -> Result<NaiveDate, i32> {
    let year = args.word(0);
    if !(1..=9999).contains(&year) {
        return Err(VALUE_ERROR);
    }
    NaiveDate::from_ymd_opt(year as i32, unsigned(args, 1)?, unsigned(args, 2)?).ok_or(VALUE_ERROR)
}

fn time(args: Arguments<'_>, start: usize) -> Result<NaiveTime, i32> {
    NaiveTime::from_hms_opt(
        unsigned(args, start)?,
        unsigned(args, start + 1)?,
        unsigned(args, start + 2)?,
    )
    .ok_or(VALUE_ERROR)
}

fn date_record(date: NaiveDate) -> Word {
    record(
        PublicType::Date,
        vec![
            Value::Word(date.year().into()),
            Value::Word(date.month().into()),
            Value::Word(date.day().into()),
        ],
    )
}

fn instant(value: DateTime<Utc>) -> Word {
    object(Object::DateTime(value))
}

fn valid_instant(value: DateTime<Utc>) -> Result<Word, i32> {
    if !(1..=9999).contains(&value.year()) {
        return Err(VALUE_ERROR);
    }
    Ok(instant(value))
}

fn delta(value: TimeDelta) -> Word {
    object(Object::Duration(value))
}

fn get_instant(args: Arguments<'_>, index: usize) -> DateTime<Utc> {
    let Object::DateTime(value) = &*args.get(index) else {
        unreachable!()
    };
    *value
}

fn get_delta(args: Arguments<'_>, index: usize) -> TimeDelta {
    let Object::Duration(value) = &*args.get(index) else {
        unreachable!()
    };
    *value
}

fn parse_rfc3339(source: &str) -> Result<Word, i32> {
    let bytes = source.as_bytes();
    // Chrono also accepts a space separator, a Unicode minus, and silently
    // truncates fractions after the ninth digit. Do not broaden XBN's grammar.
    if !(20..=35).contains(&bytes.len())
        || !source.is_ascii()
        || !matches!(bytes[10], b'T' | b't')
        || (bytes[19] == b'.' && bytes.get(29).is_some_and(u8::is_ascii_digit))
    {
        return Err(VALUE_ERROR);
    }
    let value = DateTime::parse_from_rfc3339(source).map_err(|_| VALUE_ERROR)?;
    // Check the input year as well as the normalized UTC year in valid_instant.
    // Chrono represents a leap second with a nanosecond field >= one billion.
    if value.year() == 0 || value.nanosecond() >= 1_000_000_000 {
        return Err(VALUE_ERROR);
    }
    valid_instant(value.to_utc())
}

fn validate_format(pattern: &str) -> Result<(), i32> {
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' && !matches!(chars.next(), Some('Y' | 'm' | 'd' | 'H' | 'M' | 'S' | '%')) {
            return Err(VALUE_ERROR);
        }
    }
    Ok(())
}
