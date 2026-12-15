use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) struct Readings {
    pub wall_ms: i64,
    pub monotonic: Instant,
    pub sleep_counting: Option<Duration>,
}

const MINUTE: Duration = Duration::from_secs(60);

#[allow(dead_code)] // The schedule actor will consume this in S3.
pub(crate) fn wake_reason(last: Readings, current: Readings) -> Option<String> {
    let wall_ms = u64::try_from(i128::from(current.wall_ms) - i128::from(last.wall_ms)).ok()?;
    let wall = Duration::from_millis(wall_ms);
    let monotonic = current.monotonic.saturating_duration_since(last.monotonic);
    let excess = wall.saturating_sub(monotonic);
    let (reason, gap) = if wall > MINUTE && monotonic > MINUTE {
        ("The machine slept for", wall)
    } else if excess > MINUTE {
        let reason = match last.sleep_counting.zip(current.sleep_counting) {
            Some((before, after)) if after.saturating_sub(before).abs_diff(wall) <= MINUTE => {
                "The machine slept for"
            }
            Some(_) => "The system time jumped forward",
            None => "The machine slept or the system time jumped forward",
        };
        (reason, excess)
    } else {
        return None;
    };
    let minutes = ((gap.as_secs() + 30) / 60).max(1);
    Some(format!("{reason} {minutes} min"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn sleep_counting_now() -> Option<Duration> {
    #[cfg(target_os = "linux")]
    let clock = libc::CLOCK_BOOTTIME;
    #[cfg(target_os = "macos")]
    let clock = libc::CLOCK_MONOTONIC;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: time is a valid, writable timespec for the duration of the call.
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return None;
    }
    Some(Duration::new(
        time.tv_sec.try_into().ok()?,
        time.tv_nsec.try_into().ok()?,
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn sleep_counting_now() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_rules_classify_and_round_clock_gaps() {
        let base = Instant::now();
        for (wall, monotonic, sleep_counting, expected) in [
            (50, 50, Some(50), None),
            (
                1_800_000,
                0,
                Some(1_800_000),
                Some("The machine slept for 30 min"),
            ),
            (
                1_800_000,
                0,
                None,
                Some("The machine slept or the system time jumped forward 30 min"),
            ),
            (
                300_000,
                0,
                Some(0),
                Some("The system time jumped forward 5 min"),
            ),
            (
                120_000,
                120_000,
                Some(120_000),
                Some("The machine slept for 2 min"),
            ),
            (120_000, 120_000, None, Some("The machine slept for 2 min")),
            (59_000, 0, Some(59_000), None),
            (60_000, 60_000, None, None),
            (60_000, 0, Some(60_000), None),
            (-120_000, 120_000, Some(120_000), None),
            (89_000, 0, Some(89_000), Some("The machine slept for 1 min")),
            (91_000, 0, Some(91_000), Some("The machine slept for 2 min")),
        ] {
            let last = Readings {
                wall_ms: 0,
                monotonic: base,
                sleep_counting: sleep_counting.map(|_| Duration::ZERO),
            };
            let current = Readings {
                wall_ms: wall,
                monotonic: base + Duration::from_millis(monotonic),
                sleep_counting: sleep_counting.map(Duration::from_millis),
            };
            assert_eq!(
                wake_reason(last, current).as_deref(),
                expected,
                "wall {wall}, monotonic {monotonic}, sleep-counting {sleep_counting:?}",
            );
        }
    }
}
