//! When a request that fetches is sent again, and after what wait.

use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use super::{Error, Operation};

/// The longest wait Google can ask for that the client keeps. Whoever made the
/// call decides about a longer one.
const LONGEST_KEPT: Duration = Duration::from_secs(30);

/// How long to wait before a request for `operation` that failed with `error`
/// is sent again. `None` if it is not: `sent_again` counts how often it was,
/// and `limit` says how often it may be.
pub(crate) fn wait_before_retry(
    operation: &Operation,
    error: &Error,
    sent_again: u32,
    limit: u32,
) -> Option<Duration> {
    if operation.changes_state() || sent_again >= limit {
        return None;
    }
    let asked_for = match error {
        Error::Transport(_) => Duration::ZERO,
        // A wait that was left out can be a long one.
        Error::Api(error) if error.is_retryable() && !error.hides_wait => {
            error.retry_after.unwrap_or_default()
        }
        _ => return None,
    };
    (asked_for <= LONGEST_KEPT).then(|| backoff(sent_again).max(asked_for))
}

/// Up to 200 ms the first time, then up to twice as long each time, and up to
/// 12.8 seconds from the seventh time on. Up to half of it is left to chance,
/// so that requests that failed together do not all come back at once.
fn backoff(sent_again: u32) -> Duration {
    let longest = 200 << sent_again.min(6);
    // A random number from the standard library.
    let chance = RandomState::new().hash_one(sent_again) % (longest / 2);
    Duration::from_millis(longest - chance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_up_to_twice_as_long_each_time_until_the_seventh() {
        for (sent_again, longest) in [(0, 200), (1, 400), (5, 6400), (6, 12_800), (7, 12_800)] {
            for _ in 0..200 {
                let wait = backoff(sent_again).as_millis();
                assert!(
                    wait > longest / 2 && wait <= longest,
                    "{sent_again}: {wait}"
                );
            }
        }
        assert!(backoff(u32::MAX).as_millis() <= 12_800);
    }

    #[test]
    fn leaves_a_part_of_the_wait_to_chance() {
        let waits: std::collections::HashSet<_> = (0..50).map(|_| backoff(6)).collect();

        assert!(waits.len() > 1, "{waits:?}");
    }
}
