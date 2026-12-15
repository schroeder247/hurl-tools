//! Lets the Linux binary run on glibc 2.28 (RHEL/Rocky 8, the VS Code Remote floor).
//!
//! V8 calls `pthread_cond_clockwait` and `sem_clockwait`, which glibc added in 2.30. When
//! hurl-tools is linked against glibc 2.28 these definitions stand in for them; on newer
//! systems they take precedence over glibc's and behave the same way. Both convert the
//! deadline to `CLOCK_REALTIME` and call the timed waits every glibc has.

use libc::{c_int, clockid_t, pthread_cond_t, pthread_mutex_t, sem_t, timespec};

const NANOS: i128 = 1_000_000_000;

fn now(clock: clockid_t) -> i128 {
    let mut t = timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid, writable timespec.
    unsafe { libc::clock_gettime(clock, &mut t) };
    t.tv_sec as i128 * NANOS + t.tv_nsec as i128
}

/// The `CLOCK_REALTIME` deadline matching `abstime` on `clock`, or `None` for an
/// unsupported clock.
///
/// # Safety
/// `abstime` must point to a valid timespec.
unsafe fn realtime_deadline(clock: clockid_t, abstime: *const timespec) -> Option<timespec> {
    let t = *abstime;
    if clock == libc::CLOCK_REALTIME {
        return Some(t);
    }
    if clock != libc::CLOCK_MONOTONIC {
        return None;
    }
    let remaining = (t.tv_sec as i128 * NANOS + t.tv_nsec as i128 - now(clock)).max(0);
    let deadline = now(libc::CLOCK_REALTIME) + remaining;
    Some(timespec {
        tv_sec: (deadline / NANOS) as _,
        tv_nsec: (deadline % NANOS) as _,
    })
}

/// # Safety
/// Same contract as glibc's `pthread_cond_clockwait`.
#[no_mangle]
pub unsafe extern "C" fn pthread_cond_clockwait(
    cond: *mut pthread_cond_t,
    mutex: *mut pthread_mutex_t,
    clock: clockid_t,
    abstime: *const timespec,
) -> c_int {
    match realtime_deadline(clock, abstime) {
        Some(t) => libc::pthread_cond_timedwait(cond, mutex, &t),
        None => libc::EINVAL,
    }
}

/// # Safety
/// Same contract as glibc's `sem_clockwait`.
#[no_mangle]
pub unsafe extern "C" fn sem_clockwait(
    sem: *mut sem_t,
    clock: clockid_t,
    abstime: *const timespec,
) -> c_int {
    match realtime_deadline(clock, abstime) {
        Some(t) => libc::sem_timedwait(sem, &t),
        None => {
            *libc::__errno_location() = libc::EINVAL;
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::MaybeUninit;
    use std::time::Instant;

    fn deadline_in(ms: i64) -> timespec {
        let at = now(libc::CLOCK_MONOTONIC) + ms as i128 * 1_000_000;
        timespec {
            tv_sec: (at / NANOS) as _,
            tv_nsec: (at % NANOS) as _,
        }
    }

    #[test]
    fn cond_clockwait_times_out_on_the_monotonic_clock() {
        unsafe {
            let mut cond: pthread_cond_t = libc::PTHREAD_COND_INITIALIZER;
            let mut mutex: pthread_mutex_t = libc::PTHREAD_MUTEX_INITIALIZER;
            libc::pthread_mutex_lock(&mut mutex);
            let start = Instant::now();
            let rc = pthread_cond_clockwait(
                &mut cond,
                &mut mutex,
                libc::CLOCK_MONOTONIC,
                &deadline_in(50),
            );
            libc::pthread_mutex_unlock(&mut mutex);
            assert_eq!(rc, libc::ETIMEDOUT);
            assert!(start.elapsed().as_millis() >= 40);
            let rc = pthread_cond_clockwait(
                &mut cond,
                &mut mutex,
                libc::CLOCK_PROCESS_CPUTIME_ID,
                &deadline_in(1),
            );
            assert_eq!(rc, libc::EINVAL);
        }
    }

    #[test]
    fn sem_clockwait_takes_a_posted_semaphore_and_times_out_otherwise() {
        unsafe {
            let mut sem = MaybeUninit::<sem_t>::uninit();
            libc::sem_init(sem.as_mut_ptr(), 0, 1);
            let sem = sem.as_mut_ptr();
            assert_eq!(
                sem_clockwait(sem, libc::CLOCK_MONOTONIC, &deadline_in(50)),
                0
            );
            assert_eq!(
                sem_clockwait(sem, libc::CLOCK_MONOTONIC, &deadline_in(30)),
                -1
            );
            assert_eq!(*libc::__errno_location(), libc::ETIMEDOUT);
            libc::sem_destroy(sem);
        }
    }
}
