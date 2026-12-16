//! OTLP retry planning: bounded `Retry-After`, full jitter and attempts.
//!
//! Only explicit HTTP 429, 502, 503 and 504 are retryable, never a transport
//! or policy failure. Numeric `Retry-After` arithmetic is checked; an
//! overflowing or out-of-budget delay is treated as not fitting rather than
//! clipped into an early retry.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::{Duration, Instant, SystemTime};

/// Maximum total attempts including the initial POST.
pub(crate) const MAX_ATTEMPTS: u32 = 3;

/// Returns `true` only for the four explicit retryable HTTP statuses.
#[must_use]
pub(crate) const fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

/// Parsed `Retry-After` outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RetryAfter {
    /// No valid header value was present.
    None,
    /// Maximum valid server delay.
    Delay(Duration),
    /// A syntactically valid numeric delay overflowed the accepted range.
    Overflow,
}

fn parse_one_retry_after(value: &str, wall_now: SystemTime, now: Instant) -> RetryAfter {
    let trimmed = value.trim_matches(|c: char| c.is_ascii_whitespace());
    if trimmed.is_empty() {
        return RetryAfter::None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return match trimmed.parse::<u64>() {
            Ok(seconds) => {
                let delay = Duration::from_secs(seconds);
                if now.checked_add(delay).is_some() {
                    RetryAfter::Delay(delay)
                } else {
                    RetryAfter::Overflow
                }
            }
            Err(_) => RetryAfter::Overflow,
        };
    }
    match httpdate::parse_http_date(trimmed) {
        Ok(date) => match date.duration_since(wall_now) {
            Ok(delay) => {
                if now.checked_add(delay).is_some() {
                    RetryAfter::Delay(delay)
                } else {
                    RetryAfter::Overflow
                }
            }
            Err(_) => RetryAfter::Delay(Duration::ZERO),
        },
        Err(_) => RetryAfter::None,
    }
}

/// Parses all `Retry-After` header values, keeping the maximum valid delay.
/// Malformed values are ignored; a valid overflowing numeric value makes the
/// combined answer `Overflow`.
pub(crate) fn parse_retry_after_values<'a>(
    values: impl Iterator<Item = &'a str>,
    wall_now: SystemTime,
    now: Instant,
) -> RetryAfter {
    let mut best: RetryAfter = RetryAfter::None;
    for value in values {
        match parse_one_retry_after(value, wall_now, now) {
            RetryAfter::None => {}
            RetryAfter::Overflow => best = RetryAfter::Overflow,
            RetryAfter::Delay(delay) => match best {
                RetryAfter::Overflow => {}
                RetryAfter::Delay(current) => {
                    if delay > current {
                        best = RetryAfter::Delay(delay);
                    }
                }
                RetryAfter::None => best = RetryAfter::Delay(delay),
            },
        }
    }
    best
}

/// Uniform full-jitter source. Production uses a per-worker `RandomState`
/// hashing an incrementing nonce; tests can inject a deterministic source.
pub(crate) trait JitterSource: Send {
    /// Returns a uniformly distributed value in `0..=max_ms`.
    fn next_uniform(&mut self, max_ms: u64) -> u64;
}

/// Production jitter source backed by `std::collections::hash_map::RandomState`.
pub(crate) struct HashJitter {
    state: RandomState,
    nonce: u64,
}

impl HashJitter {
    /// Creates a new per-worker random source.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            state: RandomState::new(),
            nonce: 0,
        }
    }
}

impl JitterSource for HashJitter {
    fn next_uniform(&mut self, max_ms: u64) -> u64 {
        if max_ms == 0 {
            self.nonce = self.nonce.wrapping_add(1);
            return 0;
        }
        let nonce = self.nonce;
        self.nonce = self.nonce.wrapping_add(1);
        self.state.hash_one(nonce) % (max_ms + 1)
    }
}

/// Full-jitter inclusive maximum for retry index 0, 1:
/// `min(2000, 100 * 2^index)` milliseconds.
#[must_use]
pub(crate) const fn jitter_max_ms(index: u32) -> u64 {
    let candidate = 100u64.saturating_mul(1u64 << (if index > 20 { 20 } else { index }));
    if candidate > 2000 { 2000 } else { candidate }
}

/// Computes the delay before a retry, taking the maximum of any valid server
/// `Retry-After` delay and the jitter draw. Returns `None` when a valid
/// numeric delay overflowed and therefore cannot fit.
pub(crate) fn retry_delay(
    attempt_index: u32,
    retry_after: RetryAfter,
    jitter: &mut dyn JitterSource,
) -> Option<Duration> {
    let max_ms = jitter_max_ms(attempt_index);
    let jitter_ms = jitter.next_uniform(max_ms).min(max_ms);
    let jitter_delay = Duration::from_millis(jitter_ms);
    match retry_after {
        RetryAfter::None => Some(jitter_delay),
        RetryAfter::Overflow => None,
        RetryAfter::Delay(server) => Some(if server > jitter_delay {
            server
        } else {
            jitter_delay
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedJitter {
        next: u64,
        seen_max: Vec<u64>,
    }

    impl JitterSource for FixedJitter {
        fn next_uniform(&mut self, max_ms: u64) -> u64 {
            self.seen_max.push(max_ms);
            self.next.min(max_ms)
        }
    }

    #[test]
    fn only_four_explicit_statuses_are_retryable() {
        for status in [429, 502, 503, 504] {
            assert!(is_retryable_status(status));
        }
        for status in [200, 301, 302, 307, 308, 400, 401, 408, 500, 501, 505] {
            assert!(!is_retryable_status(status));
        }
        assert_eq!(MAX_ATTEMPTS, 3);
    }

    #[test]
    fn jitter_bounds_and_hash_source_are_in_range() {
        assert_eq!(jitter_max_ms(0), 100);
        assert_eq!(jitter_max_ms(1), 200);
        assert_eq!(jitter_max_ms(4), 1600);
        assert_eq!(jitter_max_ms(5), 2000);
        assert_eq!(jitter_max_ms(100), 2000);
        let mut source = HashJitter::new();
        for index in 0..50 {
            let value = source.next_uniform(100);
            assert!(value <= 100);
            assert_eq!(jitter_max_ms(index).min(100), 100);
        }
    }

    #[test]
    fn retry_delay_takes_max_of_server_and_jitter_and_rejects_overflow() {
        let mut jitter = FixedJitter {
            next: 50,
            seen_max: Vec::new(),
        };
        assert_eq!(
            retry_delay(0, RetryAfter::Delay(Duration::from_millis(10)), &mut jitter),
            Some(Duration::from_millis(50))
        );
        jitter.next = 10;
        assert_eq!(
            retry_delay(
                1,
                RetryAfter::Delay(Duration::from_millis(250)),
                &mut jitter
            ),
            Some(Duration::from_millis(250))
        );
        assert_eq!(jitter.seen_max, vec![100, 200]);
        assert_eq!(retry_delay(0, RetryAfter::Overflow, &mut jitter), None);
        jitter.next = 0;
        assert_eq!(
            retry_delay(0, RetryAfter::None, &mut jitter),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn retry_after_parses_seconds_http_dates_overflow_invalid_and_max() {
        let now = Instant::now();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(
            parse_retry_after_values(["0"].into_iter(), wall, now),
            RetryAfter::Delay(Duration::ZERO)
        );
        assert_eq!(
            parse_retry_after_values([" 7 "].into_iter(), wall, now),
            RetryAfter::Delay(Duration::from_secs(7))
        );
        assert_eq!(
            parse_retry_after_values(["not-a-date"].into_iter(), wall, now),
            RetryAfter::None
        );
        assert_eq!(
            parse_retry_after_values(["999999999999999999999999"].into_iter(), wall, now),
            RetryAfter::Overflow
        );
        let future = wall + Duration::from_secs(30);
        let formatted = httpdate::fmt_http_date(future);
        assert_eq!(
            parse_retry_after_values([formatted.as_str()].into_iter(), wall, now),
            RetryAfter::Delay(Duration::from_secs(30))
        );
        let past = httpdate::fmt_http_date(wall - Duration::from_secs(30));
        assert_eq!(
            parse_retry_after_values([past.as_str()].into_iter(), wall, now),
            RetryAfter::Delay(Duration::ZERO)
        );
        // Multiple valid values use the maximum, malformed ones ignored.
        assert_eq!(
            parse_retry_after_values(["5", "garbage", formatted.as_str()].into_iter(), wall, now),
            RetryAfter::Delay(Duration::from_secs(30))
        );
        assert_eq!(
            parse_retry_after_values(["5", "999999999999999999999999"].into_iter(), wall, now),
            RetryAfter::Overflow
        );
    }
}
