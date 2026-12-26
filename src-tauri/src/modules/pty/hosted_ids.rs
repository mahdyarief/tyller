//! Checked id arithmetic for hosted terminals (React `hosted_ids.rs`
//! a47cc56c, adapted: Solid has no `tyller_remote_protocol` crate yet, so
//! wire ids are plain `u64` here and checked at this boundary).
//!
//! In-process app ids stay below `HOST_ID_BASE`; hosted app ids live at
//! `HOST_ID_BASE..RESUME_FLAG`. The ranges never overlap, so a hosted id
//! can never collide with (or overwrite) a live in-process terminal.

use super::wire::RESUME_FLAG;

/// First hosted app id. Mirrors React: `RESUME_FLAG >> 1` (1 << 30).
pub(super) const HOST_ID_BASE: u32 = RESUME_FLAG >> 1;

/// Checked wire -> app id. Rejects wire ids that overflow `u32`, reach the
/// hosted base, or would land at/above the resume flag.
pub(crate) fn app_id(wire: u64) -> Result<u32, String> {
    let wire32 = u32::try_from(wire)
        .ok()
        .filter(|w| *w < HOST_ID_BASE)
        .ok_or_else(|| format!("hosted wire id {wire} is out of the mappable range"))?;
    let app = HOST_ID_BASE
        .checked_add(wire32)
        .ok_or_else(|| format!("hosted wire id {wire} overflows the app id range"))?;
    if app >= RESUME_FLAG {
        return Err(format!("hosted wire id {wire} lands in the reserved range"));
    }
    Ok(app)
}

/// App -> wire, only for ids inside the hosted range.
pub(crate) fn wire_id(id: u32) -> Option<u64> {
    (HOST_ID_BASE..RESUME_FLAG)
        .contains(&id)
        .then(|| u64::from(id - HOST_ID_BASE))
}

/// True when `id` is an in-process id (below the hosted base, nonzero).
#[cfg(test)]
pub(super) fn is_local(id: u32) -> bool {
    id != 0 && id < HOST_ID_BASE
}

/// The subset of `missing` app ids the host still lists as open.
/// Exited or unmappable ids are simply gone.
#[cfg(test)]
pub(super) fn attachable(missing: &[u32], open_wire: &[u64]) -> Vec<u32> {
    missing
        .iter()
        .copied()
        .filter(|id| wire_id(*id).is_some_and(|w| open_wire.contains(&w)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_and_wire_ids_round_trip_in_their_own_range() {
        assert_eq!(app_id(1).unwrap(), HOST_ID_BASE + 1);
        assert_eq!(wire_id(app_id(1).unwrap()), Some(1));
        assert_eq!(wire_id(1), None, "in-process id names no host shell");
        assert!(is_local(1));
        assert!(!is_local(HOST_ID_BASE));
        assert!(!is_local(0));
    }

    #[test]
    fn overflow_and_collisions_are_rejected() {
        assert!(app_id(u64::from(HOST_ID_BASE)).is_err());
        assert!(app_id(u64::MAX).is_err());
        assert_eq!(
            app_id(u64::from(HOST_ID_BASE - 1)).unwrap(),
            RESUME_FLAG - 1
        );
        assert_eq!(wire_id(RESUME_FLAG), None);
        assert_eq!(wire_id(u32::MAX), None);
        // Every hosted id stays below the resume flag the ack wire reserves.
        assert!(app_id(1).unwrap() < RESUME_FLAG);
    }

    #[test]
    fn a_view_joins_only_shells_the_host_still_holds() {
        let held = app_id(3).unwrap();
        let gone = app_id(4).unwrap();
        let stale = RESUME_FLAG + 3;
        assert_eq!(attachable(&[held, gone, stale, 7], &[3]), vec![held]);
    }
}
