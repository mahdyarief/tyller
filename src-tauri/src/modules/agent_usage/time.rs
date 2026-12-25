use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub(crate) fn opaque(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"tyller-usage-v1\0");
    hasher.update(value.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn timestamp_ms(text: &str) -> Option<u64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u64> {
        let mut value = 0u64;
        for &byte in bytes.get(range)? {
            if !byte.is_ascii_digit() {
                return None;
            }
            value = value.checked_mul(10)?.checked_add((byte - b'0') as u64)?;
        }
        Some(value)
    };
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !matches!(bytes[10], b'T' | b't') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year = digits(0..4)? as i64;
    let month = digits(5..7)? as i64;
    let day = digits(8..10)? as i64;
    let hour = digits(11..13)?;
    let minute = digits(14..16)?;
    let second = digits(17..19)?;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut index = 19usize;
    let mut millis = 0u64;
    if matches!(bytes.get(index).copied(), Some(b'.') | Some(b',')) {
        index += 1;
        let start = index;
        let mut scale = 100u64;
        while let Some(&byte) = bytes.get(index) {
            if !byte.is_ascii_digit() {
                break;
            }
            if scale > 0 {
                millis += (byte - b'0') as u64 * scale;
                scale /= 10;
            }
            index += 1;
        }
        if index == start {
            return None;
        }
    }
    let offset_seconds: i64 = match bytes.get(index).copied() {
        Some(b'Z') | Some(b'z') => {
            if index + 1 != bytes.len() {
                return None;
            }
            0
        }
        Some(sign) if sign == b'+' || sign == b'-' => {
            if index + 6 != bytes.len() || bytes[index + 3] != b':' {
                return None;
            }
            let offset_hours = digits(index + 1..index + 3)?;
            let offset_minutes = digits(index + 4..index + 6)?;
            if offset_hours > 23 || offset_minutes > 59 {
                return None;
            }
            let magnitude = (offset_hours * 3600 + offset_minutes * 60) as i64;
            if sign == b'+' {
                magnitude
            } else {
                -magnitude
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add((hour * 3600 + minute * 60 + second) as i64)?
        .checked_sub(offset_seconds)?;
    if seconds < 0 {
        return None;
    }
    (seconds as u64).checked_mul(1000)?.checked_add(millis)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
