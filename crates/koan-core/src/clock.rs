//! The wall clock, as the database and the wire store it, and `Moment`, for
//! measuring time that passes elsewhere. A wall clock set before 1970 reads as
//! the epoch.

use std::ops::{Add, Sub};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds since the unix epoch.
pub fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Milliseconds since the unix epoch.
pub fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A point on a clock that goes on while the device sleeps. Only the time
/// between two of them means anything.
///
/// `std::time::Instant` stops when the device does: on Apple platforms it is
/// `CLOCK_UPTIME_RAW`, on Linux and Android `CLOCK_MONOTONIC`. That is right
/// for work done here, and wrong for anything that happens somewhere else
/// meanwhile. A renderer plays on, and a subscription it granted runs out,
/// whether or not this device is awake to see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(Duration);

#[cfg(target_vendor = "apple")]
const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
#[cfg(not(target_vendor = "apple"))]
const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;

impl Moment {
    pub fn now() -> Self {
        let mut at = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `at` is a valid timespec to write to, and the clock is one
        // every supported system has, so the call cannot fail.
        unsafe { libc::clock_gettime(CLOCK, &mut at) };
        Self(Duration::new(at.tv_sec as u64, at.tv_nsec as u32))
    }

    pub fn elapsed(self) -> Duration {
        Self::now().since(self)
    }

    /// How long after `earlier` this is; nothing if it is before it.
    pub fn since(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

impl Add<Duration> for Moment {
    type Output = Self;
    fn add(self, by: Duration) -> Self {
        Self(self.0 + by)
    }
}

impl Sub<Duration> for Moment {
    type Output = Self;
    fn sub(self, by: Duration) -> Self {
        Self(self.0.saturating_sub(by))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_moves_forward_and_measures_from_either_side() {
        let then = Moment::now();
        std::thread::sleep(Duration::from_millis(5));
        let now = Moment::now();
        assert!(now.since(then) >= Duration::from_millis(5));
        assert_eq!(then.since(now), Duration::ZERO);
        assert!((then - Duration::from_secs(60)).elapsed() >= Duration::from_secs(60));
    }

    /// The clock that counts the time asleep, not the one `Instant` reads.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn it_is_the_clock_that_counts_sleep() {
        unsafe extern "C" {
            fn mach_continuous_time() -> u64;
            fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
        }
        let mut base = [0u32; 2];
        // SAFETY: the struct is two u32s, and the call takes no arguments.
        let ticks = unsafe {
            mach_timebase_info(&mut base);
            mach_continuous_time()
        };
        let continuous = u128::from(ticks) * u128::from(base[0]) / u128::from(base[1]);
        let apart = Moment::now().0.as_nanos().abs_diff(continuous);
        assert!(apart < 1_000_000_000, "{apart} ns apart");
    }
}
