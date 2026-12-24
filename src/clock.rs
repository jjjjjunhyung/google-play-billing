//! The clock of the system, read as a [`Timestamp`].

use jiff::Timestamp;

/// The time now, on whatever clock the system has.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub(crate) fn now() -> Timestamp {
    timestamp_of(std::time::SystemTime::now())
}

/// The time now, where the standard library has no clock.
///
/// On `wasm32-unknown-unknown` only `jiff` can tell the time. It asks
/// JavaScript if its `js` feature is on, and panics if it is not.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(crate) fn now() -> Timestamp {
    Timestamp::now()
}

/// What a system clock shows, as a [`Timestamp`].
///
/// `Timestamp::now` panics on a clock set beyond the years a `Timestamp`
/// holds. Such a clock reads as the earliest or the latest time there is
/// instead, which is all a comparison with another time needs.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
fn timestamp_of(clock: std::time::SystemTime) -> Timestamp {
    Timestamp::try_from(clock).unwrap_or(if clock < std::time::SystemTime::UNIX_EPOCH {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

#[cfg(all(test, not(all(target_family = "wasm", target_os = "unknown"))))]
mod tests {
    use std::time::{Duration, SystemTime};

    use jiff::Timestamp;

    use super::timestamp_of;

    #[test]
    fn reads_a_clock_set_beyond_the_years_a_timestamp_holds() {
        // About 12,000 years to either side of 1970.
        let far = Duration::from_secs(400_000_000_000);
        let near = SystemTime::UNIX_EPOCH + Duration::from_millis(1_500);

        assert_eq!(
            timestamp_of(near),
            Timestamp::from_millisecond(1_500).unwrap()
        );
        if let Some(late) = SystemTime::UNIX_EPOCH.checked_add(far) {
            assert_eq!(timestamp_of(late), Timestamp::MAX);
        }
        if let Some(early) = SystemTime::UNIX_EPOCH.checked_sub(far) {
            assert_eq!(timestamp_of(early), Timestamp::MIN);
        }
    }
}
