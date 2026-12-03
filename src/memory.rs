#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub use glibc::{configure_allocator, return_freed_memory};

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn configure_allocator() {}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn return_freed_memory(_: &gpui_kit::App) {}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod glibc {
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use gpui_kit::{App, AppContext};
    use libc::c_int;

    const ARENA_LIMIT: c_int = 2;
    const LARGE_BLOCK_BYTES: c_int = 128 * 1024;
    const RELEASE_DELAY: Duration = Duration::from_secs(1);
    const RELEASE_SPACING: Duration = Duration::from_secs(5);

    pub fn configure_allocator() {
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, ARENA_LIMIT);
            libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE_BLOCK_BYTES);
            libc::mallopt(libc::M_TRIM_THRESHOLD, LARGE_BLOCK_BYTES);
        }
    }

    pub fn return_freed_memory(cx: &App) {
        static SCHEDULE: Mutex<ReleaseSchedule> = Mutex::new(ReleaseSchedule {
            latest_release: None,
        });
        let delay = SCHEDULE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .schedule(Instant::now());
        let Some(delay) = delay else {
            return;
        };
        let executor = cx.background_executor().clone();
        cx.background_spawn(async move {
            executor.timer(delay).await;
            unsafe { libc::malloc_trim(0) };
        })
        .detach();
    }

    #[derive(Default)]
    struct ReleaseSchedule {
        latest_release: Option<Instant>,
    }

    impl ReleaseSchedule {
        fn schedule(&mut self, requested: Instant) -> Option<Duration> {
            let earliest = requested + RELEASE_DELAY;
            if self
                .latest_release
                .is_some_and(|release| release >= earliest)
            {
                return None;
            }
            let release = self
                .latest_release
                .map_or(earliest, |release| earliest.max(release + RELEASE_SPACING));
            self.latest_release = Some(release);
            Some(release - requested)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn release_times(requests: &[u64]) -> Vec<Option<u128>> {
            let start = Instant::now();
            let mut schedule = ReleaseSchedule::default();
            requests
                .iter()
                .map(|&millis| {
                    let requested = start + Duration::from_millis(millis);
                    schedule
                        .schedule(requested)
                        .map(|delay| (requested + delay - start).as_millis())
                })
                .collect()
        }

        #[test]
        fn releases_a_moment_after_the_memory_is_freed() {
            assert_eq!(release_times(&[0]), [Some(1000)]);
        }

        #[test]
        fn merges_requests_into_a_scheduled_release_still_a_moment_away() {
            assert_eq!(release_times(&[0, 0]), [Some(1000), None]);
            assert_eq!(
                release_times(&[0, 400, 3000, 5000]),
                [Some(1000), Some(6000), None, None]
            );
        }

        #[test]
        fn keeps_releases_seconds_apart_while_requests_keep_coming() {
            assert_eq!(
                release_times(&[0, 400, 5100, 9000, 10_100]),
                [Some(1000), Some(6000), Some(11_000), None, Some(16_000)]
            );
        }

        #[test]
        fn releases_a_moment_later_again_once_the_last_release_is_long_past() {
            assert_eq!(release_times(&[0, 60_000]), [Some(1000), Some(61_000)]);
        }
    }
}
