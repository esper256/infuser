//! Token buckets. Each allocation may burst about one second at coturn's
//! max-bps (524288). The 8 MiB/s capacity is one server-wide bucket.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

pub const MAX_BYTES_PER_SECOND: f64 = 524_288.0;
pub const GLOBAL_BYTES_PER_SECOND: f64 = 8_388_608.0;
pub const STUN_BYTES_PER_SECOND: f64 = 8_192.0;

pub struct Bucket {
    rate: f64,
    capacity: f64,
    state: Mutex<(f64, Instant)>,
    /// When set, refill uses this instant. Release builds have no field and
    /// always read the wall clock.
    #[cfg(test)]
    clock: Mutex<Option<Instant>>,
}

impl Bucket {
    pub fn new(rate: f64, capacity: f64) -> Self {
        Self {
            rate,
            capacity,
            state: Mutex::new((capacity, Instant::now())),
            #[cfg(test)]
            clock: Mutex::new(None),
        }
    }

    pub fn game() -> Self {
        Self::new(MAX_BYTES_PER_SECOND, MAX_BYTES_PER_SECOND)
    }

    pub fn global() -> Self {
        Self::new(GLOBAL_BYTES_PER_SECOND, GLOBAL_BYTES_PER_SECOND)
    }

    pub fn stun() -> Self {
        Self::new(STUN_BYTES_PER_SECOND, STUN_BYTES_PER_SECOND)
    }

    pub fn refund(&self, bytes: usize) {
        let mut state = self.state.lock().unwrap();
        state.0 = (state.0 + bytes as f64).min(self.capacity);
    }

    pub fn allow(&self, bytes: usize) -> bool {
        let mut state = self.state.lock().unwrap();
        let now = self.now();
        let elapsed = now.saturating_duration_since(state.1);
        let refill = duration_secs(elapsed) * self.rate;
        state.0 = (state.0 + refill).min(self.capacity);
        state.1 = now;
        let cost = bytes as f64;
        if state.0 < cost {
            return false;
        }
        state.0 -= cost;
        true
    }

    /// True once this source has been idle long enough for the bucket to refill.
    pub fn refilled(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        let now = self.now();
        let elapsed = now.saturating_duration_since(state.1);
        let refill = duration_secs(elapsed) * self.rate;
        state.0 = (state.0 + refill).min(self.capacity);
        state.1 = now;
        state.0 >= self.capacity
    }

    /// Wall time, unless a unit test has pinned an instant with `set_now`.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = *self.clock.lock().unwrap() {
            return now;
        }
        Instant::now()
    }

    /// Pin refill to `now` until the next call. Elapsed time is the gap
    /// between these instants, not the wall clock.
    #[cfg(test)]
    pub fn set_now(&self, now: Instant) {
        *self.clock.lock().unwrap() = Some(now);
    }

    #[cfg(test)]
    pub fn restore(&self) {
        self.state.lock().unwrap().0 = self.capacity;
    }
}

fn duration_secs(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_is_spent_then_refused() {
        let bucket = Bucket::new(0.0, 10.0);
        assert!(bucket.allow(10));
        assert!(!bucket.allow(1));
    }

    #[test]
    fn an_allocation_bursts_one_second_and_the_server_bucket_is_eight_mib() {
        let game = Bucket::game();
        assert_eq!(game.rate, MAX_BYTES_PER_SECOND);
        assert_eq!(game.capacity, MAX_BYTES_PER_SECOND);
        let global = Bucket::global();
        assert_eq!(global.rate, GLOBAL_BYTES_PER_SECOND);
        assert_eq!(global.capacity, GLOBAL_BYTES_PER_SECOND);
        let stopped = Bucket::new(0.0, GLOBAL_BYTES_PER_SECOND);
        assert!(stopped.allow(GLOBAL_BYTES_PER_SECOND as usize));
        assert!(!stopped.allow(1));
        stopped.refund(1);
        assert!(stopped.allow(1));
    }

    /// 1024 bytes at the server rate is 122.07 microseconds. The relay tests
    /// used to lose that race against the wall clock.
    #[test]
    fn a_small_spend_stays_until_the_test_advances_the_clock() {
        let bucket = Bucket::global();
        let start = Instant::now();
        bucket.set_now(start);
        assert!(bucket.allow(1024));
        assert!(!bucket.allow(GLOBAL_BYTES_PER_SECOND as usize));
        bucket.set_now(start + Duration::from_micros(122));
        assert!(!bucket.allow(GLOBAL_BYTES_PER_SECOND as usize));
        bucket.set_now(start + Duration::from_millis(1));
        assert!(bucket.allow(GLOBAL_BYTES_PER_SECOND as usize));
    }
}
