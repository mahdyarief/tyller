//! Weekday slots in local time, without a timer of their own.
use std::time::Duration;

const HOUR: i64 = 3600;
pub(super) const DAY: i64 = 24 * HOUR;
const LATE: u64 = 600;

/// Seconds east of UTC at that moment, so a slot follows daylight saving time.
#[cfg(unix)]
pub(super) fn offset(at: u64) -> Option<i64> {
    let at = libc::time_t::try_from(at).ok()?;
    // Both pointers are valid for the call, which only writes the struct.
    unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&at, &mut local).is_null()).then_some(local.tm_gmtoff)
    }
}
#[cfg(windows)]
pub(super) fn offset(at: u64) -> Option<i64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Time};
    // FILETIME counts 100 ns steps from 1601.
    const SECOND: u64 = 10_000_000;
    const UNIX_EPOCH: u64 = 11_644_473_600;
    let utc = at.checked_add(UNIX_EPOCH)?.checked_mul(SECOND)?;
    let file = FILETIME {
        dwLowDateTime: utc as u32,
        dwHighDateTime: (utc >> 32) as u32,
    };
    // Every pointer is valid for its call. A null zone means the current one.
    let local = unsafe {
        let (mut day, mut wall, mut local) = std::mem::zeroed();
        (Time::FileTimeToSystemTime(&file, &mut day) != 0
            && Time::SystemTimeToTzSpecificLocalTime(std::ptr::null(), &day, &mut wall) != 0
            && Time::SystemTimeToFileTime(&wall, &mut local) != 0)
            .then_some::<FILETIME>(local)?
    };
    let local = u64::from(local.dwHighDateTime) << 32 | u64::from(local.dwLowDateTime);
    Some((local as i64 - utc as i64) / SECOND as i64)
}

/// The first weekday 09:00 local time strictly after `after`.
pub(super) fn next_slot(after: u64, offset: impl Fn(u64) -> Option<i64>) -> Option<u64> {
    let now = i64::try_from(after).ok()?;
    let here = offset(after)?;
    let today = (now + here).div_euclid(DAY);
    (today..today + 8)
        // Day 0 was a Thursday.
        .filter(|day| (day + 3).rem_euclid(7) < 5)
        .find_map(|day| {
            let wall = day * DAY + 9 * HOUR;
            let guess = wall - offset(u64::try_from(wall - here).ok()?)?;
            let at = wall - offset(u64::try_from(guess).ok()?)?;
            (at > now).then_some(at as u64)
        })
}

#[derive(Debug, PartialEq)]
pub(in super::super) enum Phase {
    Wait(Duration),
    Moved,
    Run,
    Missed,
}
/// Short waits keep a slot right across suspend and clock changes.
pub(in super::super) fn phase(now: u64, due: u64, slot: u64) -> Phase {
    phase_at(now, due, slot, offset)
}
pub(super) fn phase_at(
    now: u64,
    due: u64,
    slot: u64,
    offset: impl Fn(u64) -> Option<i64>,
) -> Phase {
    if now > due + LATE {
        Phase::Missed
    } else if now >= due {
        Phase::Run
    } else if next_slot(now.max(slot), offset) != Some(due) {
        Phase::Moved
    } else {
        Phase::Wait(Duration::from_secs((due - now).min(LATE / 2)))
    }
}
